# Contributing

## Commits

Every commit says **what** changed and **why**. The header says what, in the
[Conventional Commits](https://www.conventionalcommits.org/) form; the body says why.

```text
fix(shell): the first page waits for the window, however late

On a slow machine (GitHub's Linux runner, no GPU) PHP was ready before the window was built, and the shell gave up
on the window after 3 s: it stayed on the loading page for good. PHP and the window now hand off, so the second of
them opens the first page.
```

- **Header**: `type(scope): subject`, at most 100 characters. Types: `feat`, `fix`, `refactor`, `perf`, `test`, `build`,
  `ci`, `docs`, `chore`, `revert`. The scope is optional and names the area: `shell`, `guard`, `php`, `linux`,
  `windows`, `macos`, `ci`.
- **Body**: required, at least 30 characters. The reason: the problem and its cause, or the decision and what it was
  weighed against. Not a list of the files touched (the diff shows those).
- Trailers (`Co-Authored-By:`) go after the body. They do not count as one.
- A pull request is squash-merged; its squash commit follows the same rules, with `(#N)` at the end of the header.

`commitlint.config.js` holds the rules, the same as the apps built on this shell. They are checked:

- before each commit, by `.githooks/commit-msg`, once a clone has run `git config core.hooksPath .githooks` (it needs
  Node.js; commitlint and what it brings come from `package-lock.json`, by hash, and run no install scripts);
- on every pull request and push to `master`, by `.github/workflows/commits.yml`, for every commit since the rule
  began.

Older history is not rewritten.

## Heavy runs

This PC is shared by every project's sessions, and on 2026-11-30 test runs started on the host made WSL2 unusable.
So everything heavy (the gate, builds, test suites, image builds) runs in a Docker container, never on the host,
within these limits:

- named `test-<project>-<suite>-<HHMM>`, with `--rm`;
- `--cpus=4 --cpuset-cpus=0-3 --memory=4g --memory-swap=4g`, and disk I/O of at most 100 MB/s
  (`--device-read-bps /dev/sdd:100mb --device-write-bps /dev/sdd:100mb`; `/dev/sdd` is WSL2's root disk,
  `findmnt -n -o SOURCE /`). Tools inside use at most 4 workers;
- at most 2 at once: before starting, `docker ps --filter name=^test-`, and wait while 2 run.

`build/scripts/limits.sh` does all of this for `gate.sh`, `build.sh` and `build-linux.sh` (`capped_run`,
`capped_build`): use it for any new script. A run that needs more (the machine short of memory in `free`, a busy
`uptime`, or a build that does not fit in 4 GB) needs the user's explicit permission first, with how much and why,
not a higher number in `limits.sh`. Stop what a run started (containers, servers) when it ends. GitHub's runners are
not shared, so the CI workflows run without these caps.

## Pins

What the builds, the hook and CI fetch is pinned by its content, not by a name that can be moved to other code:

- GitHub actions by commit, with the version as a comment; Docker images by `@sha256`; crates by `Cargo.lock`; commitlint
  by `package-lock.json`; PHP, its devel pack and the CA bundle by their SHA-256. `build/scripts/pins-test.sh` (in the
  gate) refuses an action or an image without one.
- A pin does not move by itself, so look for newer versions regularly, security fixes above all:

  ```bash
  gh api repos/actions/checkout/commits/v7 --jq .sha           # an action's commit
  docker pull -q php:8.5-cli-bookworm && docker image inspect --format '{{index .RepoDigests 0}}' php:8.5-cli-bookworm
  ```

  A new base for `stage.Dockerfile` also gets a new date in `STAGE_IMAGE` (`build.sh`).
- A build that changes an app's `Cargo.lock` prints which versions came in. Look at them before you commit it.

## Other people's code in the builds

Crates' build scripts, npm and Composer packages run during a build, with the network. They run in containers that see
the shell's repo, the app's and nothing beside them, with few privileges (`limits.sh`, `stage-mounts.sh`). A new script
mounts what it needs, never the folder that holds the projects, and never a key together with the network
(`build.sh` signs in a container of its own).
