# Contributing

Small, verified, zero-bloat pull requests with reproducible benchmarks are always welcome.
1. Fork and open a PR against `main`.
2. Ensure all CI checks and CodeQL SAST pass green before merge.
3. For security issues, see `SECURITY.md`.

## Tests

- New features and changes in behavior must come with automated tests in the same pull request.
- A bug fix should include a test that fails without the fix.
- Tests of the command line live in `tests/cli.rs`. Small unit tests live in `src/main.rs`.
- Run `cargo test --locked` before you open a pull request. CI runs the same command.

## Releases

- Versions follow [Semantic Versioning](https://semver.org/). Each release has its own version in `Cargo.toml` and a matching tag, such as `v0.1.0`.
- Each release has a summary in `CHANGELOG.md`.
