/* For the Linux CI only (.github/scripts/linux-guard-tests.sh): a library that marks each process it is loaded into,
   as /tmp/marker/<pid>-<name>. It does nothing else. */
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <sys/stat.h>
__attribute__((constructor)) static void mark(void) {
    char name[64] = "?", path[160];
    FILE *f = fopen("/proc/self/comm", "r");
    if (f) { if (fgets(name, sizeof name, f)) name[strcspn(name, "\n")] = 0; fclose(f); }
    mkdir("/tmp/marker", 0777);
    snprintf(path, sizeof path, "/tmp/marker/%d-%s", (int)getpid(), name);
    f = fopen(path, "w"); if (f) fclose(f);
}
void gtk_module_init(int *argc, char ***argv) { (void)argc; (void)argv; }
