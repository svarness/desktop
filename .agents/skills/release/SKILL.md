---
name: release
description: Use when preparing, staging, publishing or verifying a svarness/desktop GitHub release with Linux and Windows binaries.
---

# Release desktop

This is a GitHub binary release. `Cargo.toml` sets `publish = false`. Do not run `cargo publish` or change registry access. For a rehearsal, stop before tagging or publishing.

## Prepare

1. Check `git status -sb`, the `origin` URL, `gh auth status`, remote `main`, open PRs, tags, GitHub releases and drafts. Keep unrelated work out. Reuse an existing version bump or release when resuming. Never move a conflicting tag or replace a mismatched asset.
2. Set `version` to the requested Cargo version without `v`, and `tag="v$version"`. Update the package version in `Cargo.toml`, run `cargo check --offline` with cached dependencies or `cargo check` otherwise, and inspect `Cargo.lock`. Only the root package version should change for a version-only bump.
3. Run formatting, Clippy, locked tests and the private portal checks from [CI](../../../.github/workflows/ci.yml). Review the diff and submit release changes by PR. Require `check` and `windows` to pass before merging. Record the exact merged remote `main` SHA. Review changes since the previous release for the notes.

## Stage and check

1. Dispatch [release.yml](../../../.github/workflows/release.yml) once with `gh workflow run release.yml --ref main -f version="$version"`. Match both CI and staging runs to the reviewed SHA. Record run IDs and attempts. Use background tasks with `wake: true` for `gh run watch RUN_ID --exit-status`. On failure or timeout check run status and logs before retrying.
2. Require successful Linux and Windows CI, packaging and `attest` for that commit. In a fresh private directory, run `gh run download RUN_ID --pattern 'release-*' --dir "$dir"`. Do not use debug CI artifacts. Verify each `.sha256` in its own directory. Collect both archives and both `.cdx.json` files together and combine the four digest lines in `SHA256SUMS` using basenames. Run the [provenance and inventory checks](../../../SECURITY.md#release-checks) there with `tag="v$version"` and `sha` set to the reviewed staging commit instead of resolving a tag. Stop on a mismatch.
3. Inspect both archives. Expect `desktop` and `probe` (with `.exe` on Windows), `LICENSE` and `README.md` only. Check the Linux executable bits, version and `serve --help` on Linux. The packaging jobs check both native builds. Report physical desktop testing separately.

## Publish and verify

1. Recheck remote `main`, tag targets, drafts and releases. For a new tag, run `git tag -a "$tag" "$sha" -m "desktop $tag"` and `git push origin "refs/tags/$tag"`. Verify the remote tag resolves to the staged SHA.
2. Use `gh release create "$tag" --verify-tag --draft` with the two archives, both `.cdx.json` files, `SHA256SUMS` and release notes linking the staging run and verification instructions. Mention supported platforms, experimental features, runtime requirements and the comparison link. For an existing draft compare bytes first; upload only missing assets.
3. Check draft asset names and digests against the staged files before publishing with `gh release edit "$tag" --draft=false --latest` for a new stable release. Download the public assets to another empty directory, compare all five files with the staged bytes, rerun the provenance and inventory checks against the resolved tag commit, and verify Latest and the tag SHA. Report the release URL and any unverified checks.
