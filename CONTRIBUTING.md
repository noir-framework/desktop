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

- before each commit, by `.githooks/commit-msg`, once a clone has run `git config core.hooksPath .githooks` (it uses
  `npx`, so Node.js);
- on every pull request and push to `master`, by `.github/workflows/commits.yml`, for every commit since the rule
  began.

Older history is not rewritten.
