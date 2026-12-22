# How an app signs in to its web backend

An app on the shell signs in to its hosted service one of two ways, and **the app chooses** (its sign-in client's
config, in its build). Both keep the password out of the app's window: RFC 8252 asks native apps to use the system
browser, where the user sees whose page it is and the app cannot read what is typed.

| | In the browser (the default) | With a code (device code) |
| --- | --- | --- |
| Standard | OAuth 2.1 authorization code + PKCE, loopback redirect (RFC 8252 §7.3) | Device authorization grant (RFC 8628) |
| What the user does | approves in the browser that opens; the app carries on by itself | opens a link, types the code the app shows |
| Needs of the shell | the loopback listener (`signin.rs`, below) | nothing: the link opens like any outside link |
| Suits | every app on a PC with a browser | sign-in from another device, locked-down PCs whose browser cannot reach `127.0.0.1` |
| Risk | low: PKCE ties the code to the app that asked | device-code phishing (below): offer it only where needed |

Today an app may still sign in **inside the window** (`ShellConfig::remote_pages`, README). Both ways above replace
that.

## In the browser: what the shell does

PHP starts it by answering any request of the window with two headers (and a page for the window meanwhile, e.g.
"Continue in your browser"):

```text
X-Noirapi-Sign-In: https://id.example.com/authorize?response_type=code&client_id=…&scope=…&state=<random>&code_challenge=<S256>&code_challenge_method=S256
X-Noirapi-Sign-In-Return: /sign-in/done
```

1. The shell checks the request: https (http too in a debug build, for a dev server), a `state`, no `redirect_uri`,
   and a return path of the app (`/…`, never another site). Anything else is a 500, with why in `php.log`.
2. It listens on `127.0.0.1` (never `localhost`, RFC 8252 §8.3) on a port the system picks, adds
   `redirect_uri=http://127.0.0.1:<port>/cb` and opens the URL in the system browser. The server must accept any
   port for a loopback redirect (RFC 8252 §7.3).
3. The browser comes back to `/cb`. A `state` other than the one asked for gets "This is not the sign-in … is
   waiting for", and the shell waits on; ours gets "You are signed in. You can close this tab", and the listener
   closes.
4. The window goes to the return path with the answer and the redirect it used, which the token request must send
   again:

   ```text
   /sign-in/done?code=…&state=…&redirect_uri=http%3A%2F%2F127.0.0.1%3A50123%2Fcb
   /sign-in/done?error=access_denied&error_description=…&state=…
   ```

   `error=timeout` after 10 minutes. One sign-in at a time: when a newer one starts, the one before it ends without
   an answer (`php.log`: "sign-in: replaced by a newer one"), as PHP keeps only the newest `state`.
5. PHP checks `state` against the one it kept, exchanges the code at the token endpoint with the PKCE verifier and
   that `redirect_uri`, and keeps the tokens.

`php.log` notes each step ("sign-in: in the browser, back on 127.0.0.1:50123", "sign-in: signed in"), never the
code or the URL. A listener bound to `127.0.0.1` only gets no Windows Defender Firewall prompt (to confirm on an
installed app).

## With a code: what the app does

All in the app's PHP and its page; the shell adds nothing.

1. POST to the server's device authorization endpoint: `device_code`, `user_code`, `verification_uri`,
   `expires_in`, `interval`.
2. Show the user code and a link to `verification_uri` (it opens in the browser).
3. Poll the token endpoint (`grant_type=urn:ietf:params:oauth:grant-type:device_code`) every `interval` seconds:
   `authorization_pending` waits, `slow_down` adds 5 s, `expired_token` and `access_denied` end it.

**Device-code phishing.** The attacker starts the flow on their own device and sends the victim the code; the victim
really signs in, so MFA and passkeys do not stop it (the "EvilTokens" kit, about 37.5× more such pages by April
2026; the Cloud Security Alliance's first advice is to block the grant where it is not needed). So a server that
offers it:

- keeps the code 10 minutes or less;
- lets `verification_uri_complete` only pre-fill the code: approving is a POST with CSRF protection;
- shows on the approval page the device's name, its IP address and location, and the time.

## The tokens

The app keeps them in its own data, encrypted with its per-install key (`data\secret.key`, itself under DPAPI on
Windows) through sodium, which every app has (`build/scripts/extensions.sh`). Not the system's credential store:
the shell keeps one way on every system, and Linux's Secret Service is not always running.

## Not used: a custom URL scheme

A custom scheme (`myapp://`, `tauri-plugin-deep-link`) would be the fallback, not a way in: on Windows and Linux any
app can claim the same scheme, registering at run time works only there (macOS needs it in the bundle), and links
reach only an installed app.

## What stays out of the shell

The token exchange, refresh-token rotation and revocation (RFC 7009) belong to the app and its framework: noirapi's
sign-in client (both ways, chosen by config) and, for a service on noirapi, its authorization server (loopback
redirects on any port, the device authorization endpoints and their approval page).

## Sources

- RFC 8252, OAuth 2.0 for Native Apps: <https://www.rfc-editor.org/rfc/rfc8252>
- RFC 8628, OAuth 2.0 Device Authorization Grant: <https://www.rfc-editor.org/rfc/rfc8628>
- CSA research note on the device-code phishing surge (2026-04-05):
  <https://labs.cloudsecurityalliance.org/research/csa-research-note-oauth-device-code-phishing-surge-20260405/>
- WorkOS on device-code phishing and EvilTokens: <https://workos.com/blog/device-code-phishing-eviltokens>
