# Desktop security

[Report a vulnerability privately](https://github.com/svarness/desktop/security/advisories/new). Include the desktop version or commit, OS, affected command, expected and observed behaviour, and a minimal reproduction with synthetic data. Do not post a public issue, real screenshots, typed secrets or raw session logs. Revoke exposed credentials at their issuer immediately.

Security fixes target the latest stable [desktop release](https://github.com/svarness/desktop/releases/latest). Windows support is experimental. For the Svarness extension or model integration, use the [Svarness reporting channel](https://github.com/svarness/svarness/security/advisories/new). Neither channel guarantees a response time.

## Trust boundaries and data handling

- Only run [the helper](src/main.rs) as an ordinary user with a trusted client. `serve` uses standard input and output, not a network listener. Anyone controlling its input can use its granted capabilities. There is no client authentication or per-action confirmation. Do not forward the pipe to an untrusted process.
- [Screen-only mode](src/protocol.rs) disables input, not data disclosure. On [Linux](src/platform/linux/mod.rs) the helper requests a fresh portal grant. Share only the needed monitors. On [Windows](src/platform/windows/mod.rs) screen access targets all active monitors without a picker. A monitor index selects the image to save, not an access boundary.
- Frames are held in memory. A screenshot request writes a new PNG to a caller-chosen path, not restricted to the project. Use a private local directory. Unix creation mode is `0600`; Windows permissions depend on the directory. The CLI does not remove PNGs, including partial writes. Delete them after use and check backups and sync folders.
- The helper returns monitor details, file paths, request IDs, results and errors to the caller. It does not send screenshots to a model. The [optional extension](https://github.com/svarness/svarness/tree/main/extensions/desktop) reads a temporary PNG and returns image data to the agent. Removing that file does not remove session history or provider copies. Check client logging, retention and provider policy before sharing.
- `--pointer` and `--keyboard` enable real input. Focus can change, and on-screen instructions may be malicious. Never type secrets through the CLI: arguments can appear in process listings or shell history. Keep sensitive apps closed. Do not retry uncertain input automatically. Close stdin to drain queued work; interrupt the helper to cancel. Forced termination can skip key and button cleanup.

## Release checks

The `main` [ruleset](https://github.com/svarness/desktop/rules/30776497) requires both [CI jobs](.github/workflows/ci.yml), `check` and `windows`. [Dependabot](.github/dependabot.yml) checks Cargo and Actions weekly. Maintainers should review private reports, dependency and secret alerts, and failed updates; record disposition and retests privately for sensitive cases. Push protection cannot detect every secret.

[Staging](.github/workflows/release.yml) builds locked sources on GitHub-hosted runners. A separate job without a checkout attests both archives and both inventories. Publication is manual. The [CycloneDX files](scripts/sbom.py) identify the archive by SHA-256 and list Rust crates built for `desktop` and `probe`, including build-time dependencies, crate checksums and available licence declarations. They do not inventory the OS, dynamically loaded libraries, plugins or compiler, or establish licence clearance.

For releases with inventories, download all five assets into an empty directory. In that directory set `tag` to the release tag and `checkout` to the path of a trusted clone with that tag. Use Bash, Git, `sha256sum`, `jq` and a current GitHub CLI. Check the commit against the reviewed release before trusting it.

```bash
set -eu
repo=svarness/desktop
sha=$(git -C "$checkout" rev-parse "$tag^{commit}")
sha256sum -c SHA256SUMS
for platform in linux-x86_64 windows-x86_64; do
  ext=tar.gz
  if [ "$platform" = windows-x86_64 ]; then ext=zip; fi
  base="desktop-$tag-$platform"
  for file in "$base.$ext" "$base.cdx.json"; do
    gh attestation verify "$file" --repo "$repo" --deny-self-hosted-runners \
      --signer-workflow "$repo/.github/workflows/release.yml" \
      --source-ref refs/heads/main --source-digest "$sha"
  done
  digest=$(sha256sum "$base.$ext" | cut -d' ' -f1)
  jq -e --arg name "$base.$ext" --arg hash "$digest" '
    .metadata.component | .name == $name and
    any(.hashes[]; .alg == "SHA-256" and .content == $hash)' "$base.cdx.json"
done
```

A matching checksum alone does not identify the builder. Releases v0.1.0 and v0.2.0 predate this workflow. Do not use evidence from a later rebuild to verify those downloads.

## Incident response and recovery

1. Stop sharing and isolate affected clients. For a suspected release compromise, pause publication. Preserve the affected version, platform, commit, run ID, digests and sanitised observations privately.
2. The maintainer triages the private report or alert, identifies affected builds and exposures, and coordinates revocation or rotation with credential owners. Check release assets against the reviewed commit. Warn users not to run suspect builds and withdraw compromised downloads. Do not silently replace files under an existing tag.
3. Reproduce with synthetic data. Add a regression check and follow the [release procedure](.agents/skills/release/SKILL.md) for a new version. For rollback, stop clients, replace both binaries with a verified unaffected release and check `desktop --version` and `desktop serve --help` before reconnecting. If none is safe, keep sharing disabled.
4. Publish an advisory with affected and fixed versions, mitigations and residual risks. Record the timeline, remediation, verification and remaining actions in the private report. Keep raw evidence out of release notes.

## Repeatable review

Use a disposable account with synthetic windows. Record date, platform, commit, hashes, CI and staging links, outcomes and unverified steps. Run the [platform probes and private portal tests](README.md#build-and-check-from-source). Check that view mode refuses input, PNGs cannot overwrite existing files, and stopping sharing removes access. Review remaining files and client history, then rehearse rollback. CI does not exercise a real graphical session or verify an operator's notification delivery.
