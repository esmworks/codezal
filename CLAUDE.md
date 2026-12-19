# Codezal

Notes for people and coding agents working on this repository.

## Rules

- Explain a decision by its reason. Commit messages, branch names, pull request titles and descriptions, code comments,
  test names and committed documents say why something is done, not which other project it resembles; they hold no
  paths into other repositories. Code adapted from elsewhere keeps the copyright and license notice its license
  requires.
- Commit messages, pull request titles and descriptions are written in English.
- `PRD.md`, `TASKS.md` and anything under `docs/` are local working notes and stay out of the repository (they
  are in `.gitignore`).
- Keep a file to one concern, so a reader and an agent can hold it whole. When a file's code, not counting its tests,
  passes about 1000 lines, put new work in a module of its own instead of growing the file, and split an existing one
  along its concerns when a change already touches that part. Don't split a file only to bring its count down.
  `scripts/file_sizes.py` holds the limit in CI.

## Checks

The pre-push hook (`.githooks/pre-push`, turned on once with `git config core.hooksPath .githooks`) runs what CI's lint
runs: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` (the panic lints `unwrap_used`,
`expect_used`, `indexing_slicing` and others are `deny` in `Cargo.toml`), `node npm/scripts/check-versions.mjs`, and
clippy for Windows when that target is installed. It runs no tests: they run in CI on Linux and Windows, so before
pushing run the tests of the code you changed, by name: `cargo test -p <crate> <test name>`.

## Releases

A release is made only when the owner asks for one. Before tagging, main's CI must be green, the Windows job included:
the hook above checks lint only. Trigger `release-build.yml` with `--ref main`; started on the tag it skips the npm
publish job without a message. The steps are in the `release` skill.
