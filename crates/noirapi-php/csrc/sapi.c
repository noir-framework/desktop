/*
 * The noirapi desktop shell's PHP SAPI: PHP runs inside the shell's own process, with no php -S and no port.
 *
 * Built into noirapi.dll (crates/noirapi-php), which the shell loads after checking the installed files. The shell
 * (noirapi-shell-php, src/embed.rs) starts PHP once (nsp_startup), then runs requests on a few threads
 * (nsp_thread_start, nsp_handle, nsp_thread_end), and stops it on exit (nsp_shutdown). One request is a full PHP request, as under
 * php-fpm: start, run the script (the app's app.phar), shut down; nothing survives it but OPcache.
 *
 * - Settings: the same "key=value" strings php -S got as -d, parsed by PHP's own php_ini_builder_define(), so they mean
 *   exactly what they meant on the command line. No php.ini is read (php_ini_ignore).
 * - Request: method, URI, query, content type, cookies, the body (php://input; multipart bodies become $_FILES through
 *   PHP's own rfc1867 handler) and every $_SERVER entry come from the shell; nothing is read from the process.
 * - getenv(): answered from the shell's map (CONFIG, NOIRAPI_DATA, the app's secret) before the process environment,
 *   so the secret never has to be put in the environment.
 * - Response: the status and the header lines are collected in a malloc'd buffer the shell copies and frees
 *   (nsp_response_free); the body goes to the shell as PHP writes it (nsp_request.write), so it is never held here.
 * - Thread safety: on a ZTS build (Windows, php8ts.dll) every request thread has its own PHP globals (ts_resource);
 *   on an NTS build (Debian's libphp, the Linux tests) the shell uses one thread.
 *
 * Reference: PHP's own sapi/embed/php_embed.c and sapi/cli/php_cli_server.c (8.5.13), and FrankenPHP's frankenphp.c.
 *
 * History:
 * - CREATED 2026-11-28: PHP inside the shell, replacing a php -S child process.
 * - CHANGES 2026-11-28: moved into noirapi.dll (crates/noirapi-php), so the exe no longer imports php8ts.dll and the
 *   shell can check PHP's files before anything of PHP is loaded.
 * - CHANGES 2026-12-01: the body goes to the shell as it is written (nsp_request.write): it was collected in a buffer
 *   that doubled as it grew, and copied whole by the shell, so a big export was in memory twice over at least.
 * - CHANGES 2026-12-24: the app's own PHP may be encrypted in app.phar (nsp_compile_file).
 */

#include <php.h>
#include <SAPI.h>
#include <php_main.h>
#include <php_variables.h>
#include <php_ini_builder.h>
#include <zend_signal.h>
#include <zend_vm.h>

#ifdef PHP_WIN32
# include <fcntl.h>
# include <io.h>
#endif

#include <stdint.h>
#include <stdlib.h>
#include <string.h>

/* NSP_HAS_KEY and nsp_key, from NOIRAPI_SOURCE_KEY at compile time (build.rs) */
#include "source_key.h"

/* ---- the shell's side (src/embed.rs mirrors these structs) ---- */

/* One name/value pair: a $_SERVER entry or an environment variable. The name is NUL-terminated. */
typedef struct nsp_pair {
    const char *name;
    const char *value;
    size_t value_len;
} nsp_pair;

/* Takes len bytes of the response's body, in order; returns 0 (the shell notes its own write errors). */
typedef int (*nsp_write_fn)(void *context, const char *data, size_t len);

typedef struct nsp_request {
    const char *method;       /* NUL-terminated, e.g. "GET" */
    const char *uri;          /* path and query, NUL-terminated */
    const char *query;        /* the query without '?', NUL-terminated, "" for none */
    const char *content_type; /* NULL for none */
    const char *cookie;       /* the Cookie header, NULL for none */
    const char *script;       /* the file PHP runs (app.phar), NUL-terminated */
    const unsigned char *body;
    size_t body_len;
    const nsp_pair *server;   /* $_SERVER */
    size_t server_len;
    nsp_write_fn write;       /* the body, as PHP writes it */
    void *write_context;      /* passed to write */
} nsp_request;

typedef struct nsp_response {
    int status;
    char *headers;            /* "Name: value\n" lines, malloc'd */
    size_t headers_len;
    size_t peak_memory;       /* memory_get_peak_usage() of the request */
    int out_of_memory;        /* the headers' buffer could not grow: they are incomplete */
} nsp_response;

typedef void (*nsp_log_fn)(const char *message, size_t length);

/* ---- state ---- */

typedef struct buffer {
    char *data;
    size_t len;
    size_t cap;
} buffer;

/* SG(server_context) of a running request */
typedef struct context {
    const nsp_request *request;
    size_t body_read;
    buffer headers;
    int status;
    int out_of_memory;
} context;

static nsp_log_fn log_fn = NULL;
static nsp_pair *env = NULL;
static size_t env_len = 0;
static char *ini_entries = NULL;

static int append(context *c, buffer *b, const char *data, size_t len)
{
    if (len > b->cap - b->len) {
        size_t cap = b->cap ? b->cap : 8192;
        while (cap - b->len < len) {
            if (cap > ((size_t) -1) / 2) {
                c->out_of_memory = 1;
                return 0;
            }
            cap *= 2;
        }
        char *grown = realloc(b->data, cap);
        if (grown == NULL) {
            c->out_of_memory = 1;
            return 0;
        }
        b->data = grown;
        b->cap = cap;
    }
    memcpy(b->data + b->len, data, len);
    b->len += len;

    return 1;
}

static context *current(void)
{
    return (context *) SG(server_context);
}

/* ---- the app's encrypted PHP ---- */

/*
 * An app may ask for its own PHP to be encrypted in app.phar (desktop.conf, ENCRYPT_SOURCE; build/scripts/
 * encrypt-source.php). Such a file is
 *
 *     "NSPENC1\n"  nonce (12 bytes)  ChaCha20(key, nonce; "NSPENC1\n" + the PHP file)
 *
 * and is decrypted here, in memory, when PHP compiles it. The key is made anew for every build and compiled into this
 * library, so whoever takes the library apart has it: this stops reading the code by opening the archive, no more. That
 * the file is the build's own is not checked here but by the shell, which checks app.phar's SHA-256 at launch.
 */
#define NSP_MAGIC "NSPENC1\n"
#define NSP_MAGIC_LEN 8
#define NSP_NONCE_LEN 12

static zend_op_array *(*next_compile_file)(zend_file_handle *file, int type) = NULL;

static uint32_t load32(const unsigned char *p)
{
    return (uint32_t) p[0] | (uint32_t) p[1] << 8 | (uint32_t) p[2] << 16 | (uint32_t) p[3] << 24;
}

static uint32_t rotl32(uint32_t x, int n)
{
    return x << n | x >> (32 - n);
}

#define NSP_QUARTER(a, b, c, d) \
    x[a] += x[b]; x[d] = rotl32(x[d] ^ x[a], 16); \
    x[c] += x[d]; x[b] = rotl32(x[b] ^ x[c], 12); \
    x[a] += x[b]; x[d] = rotl32(x[d] ^ x[a], 8); \
    x[c] += x[d]; x[b] = rotl32(x[b] ^ x[c], 7)

/* RFC 8439's ChaCha20, the block counter from 0: len bytes of in, XORed with the key stream, to out. A file of 256 GB
 * would wrap the counter; PHP reads none. */
static void chacha20(unsigned char *out, const unsigned char *in, size_t len, const unsigned char *key,
                     const unsigned char *nonce)
{
    uint32_t state[16] = {0x61707865, 0x3320646e, 0x79622d32, 0x6b206574};
    for (int i = 0; i < 8; i++) {
        state[4 + i] = load32(key + 4 * i);
    }
    for (int i = 0; i < 3; i++) {
        state[13 + i] = load32(nonce + 4 * i);
    }

    for (size_t at = 0; at < len; at += 64, state[12]++) {
        uint32_t x[16];
        memcpy(x, state, sizeof(x));
        for (int round = 0; round < 10; round++) {
            NSP_QUARTER(0, 4, 8, 12);
            NSP_QUARTER(1, 5, 9, 13);
            NSP_QUARTER(2, 6, 10, 14);
            NSP_QUARTER(3, 7, 11, 15);
            NSP_QUARTER(0, 5, 10, 15);
            NSP_QUARTER(1, 6, 11, 12);
            NSP_QUARTER(2, 7, 8, 13);
            NSP_QUARTER(3, 4, 9, 14);
        }
        size_t n = len - at < 64 ? len - at : 64;
        for (size_t i = 0; i < n; i++) {
            uint32_t word = x[i / 4] + state[i / 4];
            out[at + i] = in[at + i] ^ (unsigned char) (word >> (8 * (i % 4)));
        }
    }
}

/*
 * PHP's compiler for files, behind OPcache's (which asks only for what it does not hold). A file that is encrypted and
 * cannot be decrypted is a fatal error, never handed on: without "<?php" in it PHP would print it to the page.
 */
static zend_op_array *nsp_compile_file(zend_file_handle *file, int type)
{
    /* app.phar itself (not a file in it): phar's own hook reads its stub; here it would be read whole */
    const char *name = file->filename != NULL ? ZSTR_VAL(file->filename) : "";
    if (strstr(name, ".phar") != NULL && strstr(name, "://") == NULL) {
        return next_compile_file(file, type);
    }

    char *buf = NULL;
    size_t len = 0;
    if (zend_stream_fixup(file, &buf, &len) == FAILURE) {
        /* as compile_file() ends here (zend_language_scanner.l); handed on, it would open the file and warn once more */
        if (!EG(exception)) {
            zend_message_dispatcher(type == ZEND_REQUIRE ? ZMSG_FAILED_REQUIRE_FOPEN : ZMSG_FAILED_INCLUDE_FOPEN, name);
        }

        return NULL;
    }
    /* what was read stays in file->buf, where the compiler finds it */
    if (len < NSP_MAGIC_LEN || memcmp(buf, NSP_MAGIC, NSP_MAGIC_LEN) != 0) {
        return next_compile_file(file, type);
    }

    if (NSP_HAS_KEY && len >= NSP_MAGIC_LEN + NSP_NONCE_LEN + NSP_MAGIC_LEN) {
        const unsigned char *nonce = (const unsigned char *) buf + NSP_MAGIC_LEN;
        size_t sealed = len - NSP_MAGIC_LEN - NSP_NONCE_LEN;
        size_t size = sealed - NSP_MAGIC_LEN;
        /* as zend_stream_fixup() leaves one: PHP's scanner reads up to ZEND_MMAP_AHEAD zeros past the end */
        unsigned char *plain = safe_emalloc(1, sealed, ZEND_MMAP_AHEAD);
        chacha20(plain, nonce + NSP_NONCE_LEN, sealed, nsp_key, nonce);
        if (memcmp(plain, NSP_MAGIC, NSP_MAGIC_LEN) == 0) {
            memmove(plain, plain + NSP_MAGIC_LEN, size);
            memset(plain + size, 0, NSP_MAGIC_LEN + ZEND_MMAP_AHEAD);
            efree(file->buf);
            file->buf = (char *) plain;
            file->len = size;

            return next_compile_file(file, type);
        }
        efree(plain);
    }

    zend_error_noreturn(E_COMPILE_ERROR, "%s is encrypted for another build of the app: reinstall the app", name);
}

static PHP_MINIT_FUNCTION(nsp)
{
    next_compile_file = zend_compile_file;
    zend_compile_file = nsp_compile_file;

    return SUCCESS;
}

/* Only for its MINIT: it runs with the other modules', before OPcache puts its own hook in front of this one. */
static zend_module_entry nsp_module_entry = {
    STANDARD_MODULE_HEADER,
    "noirapi-shell",
    NULL,
    PHP_MINIT(nsp),
    NULL,
    NULL,
    NULL,
    NULL,
    NO_VERSION_YET,
    STANDARD_MODULE_PROPERTIES,
};

/* 1 when this library can read an app's encrypted PHP. */
int nsp_has_source_key(void)
{
    return NSP_HAS_KEY;
}

/* ---- the SAPI ---- */

static int nsp_module_startup(sapi_module_struct *module)
{
    return php_module_startup(module, &nsp_module_entry);
}

static int nsp_deactivate(void)
{
    return SUCCESS;
}

static size_t nsp_ub_write(const char *str, size_t len)
{
    context *c = current();
    if (c != NULL) {
        c->request->write(c->request->write_context, str, len);
    } else if (log_fn != NULL) {
        /* output outside a request (startup): to the log, not lost */
        log_fn(str, len);
    }

    return len;
}

static void nsp_flush(void *server_context)
{
    (void) server_context;
}

static char *nsp_getenv(const char *name, size_t name_len)
{
    for (size_t i = 0; i < env_len; i++) {
        if (strlen(env[i].name) == name_len && memcmp(env[i].name, name, name_len) == 0) {
            /* sapi_getenv() estrdup()s it */
            return (char *) env[i].value;
        }
    }

    return NULL;
}

static int nsp_send_headers(sapi_headers_struct *headers)
{
    context *c = current();
    if (c == NULL) {
        return SAPI_HEADER_SENT_SUCCESSFULLY;
    }

    c->status = headers->http_response_code > 0 ? headers->http_response_code : 200;

    zend_llist_position pos;
    sapi_header_struct *h = (sapi_header_struct *) zend_llist_get_first_ex(&headers->headers, &pos);
    while (h != NULL) {
        append(c, &c->headers, h->header, h->header_len);
        append(c, &c->headers, "\n", 1);
        h = (sapi_header_struct *) zend_llist_get_next_ex(&headers->headers, &pos);
    }

    return SAPI_HEADER_SENT_SUCCESSFULLY;
}

static size_t nsp_read_post(char *buffer, size_t count)
{
    context *c = current();
    if (c == NULL) {
        return 0;
    }

    size_t left = c->request->body_len - c->body_read;
    size_t n = count < left ? count : left;
    if (n > 0) {
        memcpy(buffer, c->request->body + c->body_read, n);
        c->body_read += n;
    }

    return n;
}

static char *nsp_read_cookies(void)
{
    context *c = current();

    return c != NULL ? (char *) c->request->cookie : NULL;
}

static void nsp_register_variables(zval *track_vars)
{
    context *c = current();
    if (c == NULL) {
        return;
    }

    for (size_t i = 0; i < c->request->server_len; i++) {
        const nsp_pair *p = &c->request->server[i];
        php_register_variable_safe(p->name, p->value, p->value_len, track_vars);
    }
}

static void nsp_log_message(const char *message, int syslog_type)
{
    (void) syslog_type;
    if (log_fn != NULL) {
        log_fn(message, strlen(message));
    }
}

static sapi_module_struct nsp_module = {
    .name = "noirapi-shell",
    .pretty_name = "noirapi desktop shell",
    .startup = nsp_module_startup,
    .shutdown = php_module_shutdown_wrapper,
    .deactivate = nsp_deactivate,
    .ub_write = nsp_ub_write,
    .flush = nsp_flush,
    .getenv = nsp_getenv,
    .sapi_error = zend_error,
    .send_headers = nsp_send_headers,
    .read_post = nsp_read_post,
    .read_cookies = nsp_read_cookies,
    .register_server_variables = nsp_register_variables,
    .log_message = nsp_log_message,
};

/* ---- what the shell calls ---- */

/* 1 on a thread-safe build (more than one request thread), 0 otherwise. */
int nsp_is_zts(void)
{
#ifdef ZTS
    return 1;
#else
    return 0;
#endif
}

/*
 * OPcache's file cache stores a compiled script's opcode handlers as numbers, through a table PHP builds the first time
 * one is needed, without a lock (zend_serialize_opcode_handler, PHP 8.5.13: it sets the table's pointer before it fills
 * the table). Two request threads compiling their first scripts at once could find it half built and crash
 * (0xC0000005 in zend_serialize_opcode_handler, seen on Windows CI, 2026-11-29; the same code runs on every ZTS build).
 * So it is built here, once, on the thread that starts PHP, before any request thread runs: a NOP's handler, turned
 * into its number.
 *
 * Reported upstream: https://github.com/php/php-src/issues/25910 (also 8.4.28; reproducer and patch linked there).
 * Keep this until every PHP the shell ships has the fix; it is harmless after that (the table is only built early).
 */
static void build_handler_table(void)
{
    zend_op op;
    memset(&op, 0, sizeof(op));
    op.opcode = ZEND_NOP;
    op.op1_type = IS_UNUSED;
    op.op2_type = IS_UNUSED;
    op.result_type = IS_UNUSED;
    zend_vm_set_opcode_handler(&op);
    zend_serialize_opcode_handler(&op);
}

/*
 * Starts PHP on the calling thread, which may then run requests itself. settings: "key=value" strings, as php -S got
 * them after -d. environment: what getenv() answers before the process environment (copied). threads: how many
 * threads will run requests. Returns 0, or a negative number for the step that failed.
 */
int nsp_startup(const char *const *settings, size_t settings_len, const nsp_pair *environment, size_t environment_len,
                int threads, nsp_log_fn log)
{
    log_fn = log;

    env = calloc(environment_len ? environment_len : 1, sizeof(nsp_pair));
    if (env == NULL) {
        return -1;
    }
    for (size_t i = 0; i < environment_len; i++) {
        char *name = strdup(environment[i].name);
        char *value = malloc(environment[i].value_len + 1);
        if (name == NULL || value == NULL) {
            free(name);
            free(value);
            return -1;
        }
        memcpy(value, environment[i].value, environment[i].value_len);
        value[environment[i].value_len] = '\0';
        env[i].name = name;
        env[i].value = value;
        env[i].value_len = environment[i].value_len;
        env_len = i + 1;
    }

#ifdef ZTS
    if (!php_tsrm_startup_ex(threads > 0 ? threads : 1)) {
        return -2;
    }
#else
    (void) threads;
#endif
    zend_signal_startup();
    sapi_startup(&nsp_module);

#ifdef PHP_WIN32
    /* as php.exe does: files and streams are binary unless asked otherwise */
    _fmode = _O_BINARY;
#endif

    /* after sapi_startup(), which clears ini_entries */
    struct php_ini_builder ini;
    php_ini_builder_init(&ini);
    for (size_t i = 0; i < settings_len; i++) {
        php_ini_builder_define(&ini, settings[i]);
    }
    ini_entries = php_ini_builder_finish(&ini);
    nsp_module.ini_entries = ini_entries;
    nsp_module.php_ini_ignore = 1;
    nsp_module.php_ini_ignore_cwd = 1;
    nsp_module.phpinfo_as_text = 1;

    if (nsp_module.startup(&nsp_module) == FAILURE) {
        return -3;
    }
    build_handler_table();

    return 0;
}

/* Gives a request thread its own PHP globals (ZTS). Called once on every request thread but the one that started PHP. */
void nsp_thread_start(void)
{
#ifdef ZTS
    (void) ts_resource(0);
#endif
}

/* Frees what nsp_thread_start() made, before the thread ends. */
void nsp_thread_end(void)
{
#ifdef ZTS
    ts_free_thread();
#endif
}

/*
 * Runs one request on the calling thread. Fills response (free it with nsp_response_free) and returns 0, or -1 when
 * PHP could not start the request (response then holds whatever came out, usually nothing).
 */
int nsp_handle(const nsp_request *request, nsp_response *response)
{
    context c;
    memset(&c, 0, sizeof(c));
    c.request = request;
    c.status = 200;
    memset(response, 0, sizeof(*response));

    SG(server_context) = &c;
    SG(options) |= SAPI_OPTION_NO_CHDIR;
    SG(request_info).request_method = request->method;
    SG(request_info).query_string = (char *) request->query;
    SG(request_info).request_uri = (char *) request->uri;
    SG(request_info).path_translated = (char *) request->script;
    SG(request_info).content_type = request->content_type;
    SG(request_info).content_length = (zend_long) request->body_len;
    SG(request_info).proto_num = 1001;
    SG(request_info).headers_only = strcmp(request->method, "HEAD") == 0;
    SG(sapi_headers).http_response_code = 200;

    int result = -1;
    if (php_request_startup() == SUCCESS) {
        zend_file_handle file;
        zend_stream_init_filename(&file, request->script);
        file.primary_script = 1;

        zend_try {
            php_execute_script(&file);
        } zend_end_try();

        zend_destroy_file_handle(&file);
        response->peak_memory = zend_memory_peak_usage(false);
        result = 0;
    }
    /* sends the headers if nothing was printed, flushes the output, ends the request */
    php_request_shutdown(NULL);
    SG(server_context) = NULL;
    SG(request_info).request_method = NULL;
    SG(request_info).query_string = NULL;
    SG(request_info).request_uri = NULL;
    SG(request_info).path_translated = NULL;
    SG(request_info).content_type = NULL;

    response->status = c.status;
    response->headers = c.headers.data;
    response->headers_len = c.headers.len;
    response->out_of_memory = c.out_of_memory;

    return result;
}

void nsp_response_free(nsp_response *response)
{
    free(response->headers);
    response->headers = NULL;
}

/*
 * Points stderr at the shell's log (appended, unbuffered). PHP writes there what it says just before it ends the
 * process itself, where no log handler runs: "Hard memory limit of … exhausted" (_exit(137), zend_alloc.c, since 8.4.28
 * and 8.5.13) and a fatal error in an extension's request shutdown (_exit(1), zend_API.c). A Windows app has no
 * console, so those lines were lost and the window just vanished. path: NUL-terminated, UTF-16 on Windows (any user
 * name), the system's bytes elsewhere. Called before nsp_startup(). Returns 0, or -1 if the file could not be opened.
 *
 * freopen(), not dup2() onto fd 2: in a Windows app without a console the C runtime marks stderr as having no
 * descriptor, and a stream so marked ignores fd 2. The runtime is the one php8ts.dll uses (both link the UCRT), so
 * PHP's fprintf(stderr) lands here too.
 */
int nsp_stderr_to(const void *path)
{
#ifdef PHP_WIN32
    if (_wfreopen((const wchar_t *) path, L"ab", stderr) == NULL) {
        return -1;
    }
    /* Rust's own panic messages (GetStdHandle) go there too */
    SetStdHandle(STD_ERROR_HANDLE, (HANDLE) _get_osfhandle(_fileno(stderr)));
#else
    if (freopen((const char *) path, "a", stderr) == NULL) {
        return -1;
    }
#endif
    /* _exit() flushes no stdio buffer: unbuffered, or the last words stay in memory */
    setvbuf(stderr, NULL, _IONBF, 0);

    return 0;
}

/* Stops PHP: on the thread that started it, after every other request thread called nsp_thread_end(). */
void nsp_shutdown(void)
{
    php_module_shutdown();
    sapi_shutdown();
#ifdef ZTS
    tsrm_shutdown();
#endif
    free(ini_entries);
    ini_entries = NULL;
    for (size_t i = 0; i < env_len; i++) {
        free((char *) env[i].name);
        free((char *) env[i].value);
    }
    free(env);
    env = NULL;
    env_len = 0;
    log_fn = NULL;
}
