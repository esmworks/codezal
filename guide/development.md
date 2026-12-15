# Development

This page covers running the tests, the toolchain and pre-push hook, the layout of the crates, and how a release is made.

## Tests

```bash
cargo test -p codezal-core          # one crate
cargo test -p codezal --test conformance
```

The end-to-end tests need `python3`, and fail without it; `CODEZAL_SKIP_PYTHON_TESTS=1` skips them. The rewind tests
need `git` in the same way, and `CODEZAL_SKIP_GIT_TESTS=1` skips them. `tools/acp-record` holds scripted providers
and a recorder that runs fixed scenarios against an ACP agent; `fixtures/` holds recordings of two other ACP agents.
The conformance test runs the same scenarios against `codezal acp` and checks that the order of messages, tool status
changes, stop reasons, errors and session replay match what those agents do.

## Toolchain and lint

`rust-toolchain.toml` pins the Rust that builds and lints Codezal, here and in CI, so clippy finds the same things
in both. `git config core.hooksPath .githooks` turns on a pre-push hook that runs CI's lint before a branch is
pushed: formatting, clippy, the version check, and clippy for Windows on the crates that build for it on another
system, once `rustup target add x86_64-pc-windows-msvc` has added that target. The tests stay in CI.

## Layout

| Path | What |
| --- | --- |
| `crates/protocol` | JSON-RPC framing and ACP v1 types |
| `crates/exec` | Shell commands in their own process groups, the watchdog, environment scrubbing |
| `crates/providers` | Chat Completions, Responses and Anthropic Messages clients over one history format |
| `crates/store` | Session files |
| `crates/tools` | Built-in tools and the MCP client |
| `crates/core` | Sessions, the turn loop and the ACP server |
| `crates/client` | ACP client that runs `codezal acp` as a child |
| `crates/tui` | Terminal UI |
| `apps/codezal` | The `codezal` binary |
| `npm/` | npm launcher and packaging scripts |

## Releasing

The command line tool and the desktop app share one version, from 2.2.0 on.

1. Set the version in `Cargo.toml` (`[workspace.package]`), in `apps/desktop/Cargo.toml`, and in
   `npm/codezal/package.json` with its `optionalDependencies`. `node npm/scripts/check-versions.mjs` fails while any of
   them differ; the pre-push hook and CI's lint job run it. Commit to `main`.
2. Run the `release-build` workflow from `main` with "publish" ticked. It builds the five platform packages and the
   main package, then publishes them to npm. npm trusts this workflow for every Codezal package (trusted
   publishing), so no npm token or one-time password is involved, and each package gets a provenance statement.
   A version already on npm is skipped, so a run that fails halfway can be run again.
3. Tag the commit `v<version>` and open its GitHub release.
4. Make the macOS disk image with `apps/desktop/scripts/package-macos.sh` on a Mac with a Developer ID certificate
   and a notarytool keychain profile (`xcrun notarytool store-credentials codezal-notary --team-id <team>`, once).
   It builds the window and the `codezal` agent from the same checkout, puts the agent inside `Codezal.app`, signs
   and notarizes both the app and its disk image, and leaves `apps/desktop/dist/Codezal-<version>-<arch>.dmg`.
   Attach it to the release.
5. Run the `desktop` workflow by hand with `release` set to the tag. It builds the Windows zip and the Linux
   tar.gz and AppImage, each with the agent beside the window, and attaches them to the release. These packages
   are not signed yet, so the workflow adds a line saying so to the release notes.

### Updates in the desktop app

The desktop app looks for a newer release among both `v<version>` tags and the older `desktop-v<version>` tags, and
offers the package for its own system. A `v*` release without a window package is passed over.

### Releases and tags

Every version has one release, holding the npm notes and every desktop package. 2.2.0 is the one exception to the
tag: the window up to 2.1.0 looks only at `desktop-v*` tags, so 2.2.0 is released as `desktop-v2.2.0` alone. From
2.3.0 on releases are tagged `v<version>`.
