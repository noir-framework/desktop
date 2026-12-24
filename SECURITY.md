# Security

## Reporting a problem

Please do not open a public issue. Use **Security > Report a vulnerability** on this repository's GitHub page. Say what
an attacker needs, what they get, and how to see it. Only the newest version gets fixes.

## What the shell protects, and from whom

- **A page in the window** (a script injected into the app, a link somebody wrote): it reaches the app's PHP as any web
  page would, and nothing of the PC. No page has Tauri's IPC; links open only web and mail addresses, in the browser;
  files are sent only from the app's `data\` and `temp\`, never its secret.
- **The network**: updates come over HTTPS and are installed only with a signature for that very version, made with a key
  that is not in the build; PHP checks servers against a CA bundle; no port is open on Windows.
- **Other programs on the PC**, as far as they have fewer rights than the user: on Linux the app's local port needs the
  token of that start; a release build keeps debuggers out of its window.
- **Changed files**: the exe checks PHP, the extensions and the app's code against its own list before it loads any.

The installer is no safe place: `app.phar` is a plain archive, and anybody who has the installer can read the app's PHP
code and its desktop config. The build refuses keys and the build PC's paths in it (`build/scripts/staged-leaks.sh`), but
only the app can leave out code that is the server's business (`STAGE_PATHS`, `POST_STAGE`).

An app can have its own PHP encrypted in there (`ENCRYPT_SOURCE=1` in `desktop.conf`). That keeps the code from being read
by opening the archive, and from people who look no further. It is no protection against somebody who takes the app
apart: `noirapi.dll` has to hold the key, and PHP the decrypted code in memory. So it changes nothing about the rule
above: no password, key or server address that must stay secret belongs in an app, encrypted or not. Templates
(`.latte`), SQL, the neon config and what the browser gets are not encrypted.

Not covered: a program that already runs as the same user can do what the user can, replace the exe included, or
the compiled PHP code OPcache keeps in the app's `temp\opcache`; an unsigned exe (code signing is the app's); what the
app's own PHP code allows.
