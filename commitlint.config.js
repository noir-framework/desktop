// Every commit says what (the header: type(scope): subject) and why (the body). commitlint checks the form; the body
// must give the reason: the problem, its cause or the decision, not a list of files (CONTRIBUTING.md). The same rules
// as the apps built on this shell. Run by .githooks/commit-msg and by .github/workflows/commits.yml.
module.exports = {
  extends: ['@commitlint/config-conventional'],
  rules: {
    'body-empty': [2, 'never'],
    'body-min-length': [2, 'always', 30],
  },
};
