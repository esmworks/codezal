---
name: release
description: Make a Codezal release ("yeni versiyon yayınla"): version bump, tag, GitHub release, npm publish and the signed macOS disk image
---

The owner asking for a new version covers the whole sequence below, including the macOS disk image; do not ask again
before the image build. Run the heavy builds one at a time, with nothing else heavy running.

1. Check main's CI is green, the Windows job included (`gh run list --branch main`). The pre-push hook checks lint
   only.
2. Release commit "Release X": the version in the root `Cargo.toml`, `apps/desktop/Cargo.toml` and
   `npm/codezal/package.json`, then both `Cargo.lock` files. `node npm/scripts/check-versions.mjs` must pass.
3. Tag `vX`, push main and the tag, `gh release create vX`.
4. Run `release-build.yml` with `publish=true` and `--ref main` (not `--ref vX`: the npm publish job runs only on
   main and is skipped silently otherwise).
5. `desktop.yml` attaches the Linux and Windows packages when the release is published. The macOS image is built on
   this Mac with `apps/desktop/scripts/package-macos.sh` (signs, has Apple notarize it, writes to
   `apps/desktop/dist`); upload it to the release.
