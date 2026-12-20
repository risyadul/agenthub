# AgentHub v0.1 release checklist

Record the commit, tag, OS version, CPU, installation channel and results for each machine. Keep one-time codes, credentials and local paths out of public evidence.

## Required harness checks

- [ ] Confirm the [nightly contract](../.github/workflows/nightly-harness-contract.yml) passes for Claude Code, Codex and Antigravity. Record the CLI versions and run URL.
- [ ] **Run `agy mcp list` locally before every release.** Use a disposable profile with a synthetic `~/.gemini/config/mcp_config.json` fixture. Confirm the command succeeds and lists the expected server ID. Record the OS, CLI version and result. A missing CLI or failed check blocks release.

Keep the local check mandatory until the first successful hosted Ubuntu run. The [public installer](https://antigravity.google/cli/install.sh) provided a [Linux x64 manifest](https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests/linux_amd64.json). On 2026-12-20 a clean Ubuntu 24.04 ARM64 VM installed version 1.6.1 with a temporary home and no credentials. Both `agy --version` and `agy mcp list` exited 0 and the synthetic stdio server appeared as enabled. The nightly job repeats the check on `ubuntu-latest`.

## Before tagging

- [ ] Review the final integrated commit. Confirm all six Relay screens, harness workflows and accessibility tests are complete. Require green CI on macOS, Linux and Windows Beta.
- [ ] Match the workspace version in `Cargo.toml` and `dist-workspace.toml`. Review the pinned cargo-dist download and action SHAs. Run **Release** from the PR or by manual dispatch. Both paths build and test without signing, attesting, creating a release or updating the tap.
- [ ] Check the six native jobs and the three installer jobs. The stripped executable including Relay must be at most 15 MB (15,000,000 bytes, decimal) on every target. Check the `release` workflow artifact for four tarballs, two ZIPs, both installers, `agenthub.rb` and `SHA256SUMS`. The manifest covers the other nine files.
- [ ] On a clean account, unpack that workflow artifact into `release/`. Run `python3 scripts/ci/release-smoke.py --install release` (use `python` on Windows). This uses local archives, a disposable home and a test-only credential. Confirm version, clean doctor output and embedded Relay HTML returned by `GET /` with `Host: 127.0.0.1:<port>`.
- [ ] Confirm the owner controls release tags and has configured the GitHub permissions for release creation, OIDC and attestations. For automatic formula updates, initialize `risyadul/homebrew-tap` and set `HOMEBREW_TAP_TOKEN` with contents write on that repository only. Without it the tap step skips. No crates.io credentials are needed.

To repeat the native smoke locally from the repository root, use the pinned Rust toolchain, Node 24 and pnpm 10.32.1. On Linux install the matching Rust musl target and add `--target aarch64-unknown-linux-musl` or `--target x86_64-unknown-linux-musl` to the build, then adjust the binary path. The workflow uses rust-lld for musl.

```sh
pnpm --dir ui install --frozen-lockfile
pnpm --dir ui build
CARGO_PROFILE_RELEASE_STRIP=symbols cargo build --locked --release -p hub-cli
python3 scripts/ci/release-smoke.py target/release/agenthub
```

The native jobs supply `inputs/<target>/agenthub` (or `agenthub.exe`) to a single cargo-dist job. This lets the shell installer and Homebrew formula use hashes of the actual archives. To repeat packaging in a clean Linux checkout with all six inputs, use cargo-dist 0.34.0 and Python 3.11+.

```sh
dist build --artifacts=all --tag=v0.1.0
python3 scripts/ci/release-assets.py
cd release
sha256sum --check SHA256SUMS
```

The tag argument selects release metadata locally. Only a matching version-tag push to `risyadul/agenthub` enables publication. Use the staged installers in `release/`. They keep package receipts outside private AgentHub storage, require SHA-256 verification and label Windows Beta.

## Real-machine dogfood

Run each row on arm64 and x86_64 in a disposable user account. Use fictional server names and disposable credentials. Keep the three harnesses installed for the integration pass.

| Platform | Checks |
| --- | --- |
| macOS | Install with Homebrew and separately with `sh install.sh`. Confirm the stable command path with `command -v agenthub`. Compare with a verified browser download. Browser quarantine can trigger Gatekeeper because v0.1 has no Developer ID notarization. Homebrew and shell downloads usually avoid that quarantine. Record any MDM or Gatekeeper intervention. Never disable security controls. |
| Linux | Install with `sh install.sh` on both a glibc and a musl system. Check `file ~/.local/bin/agenthub` for static linkage. Repeat without a desktop session or D-Bus using `agenthub ui --no-open`. Test Homebrew separately when available. |
| **Windows Beta** | Test `.\install.ps1` and the matching MSVC ZIP separately. Check `Get-Command agenthub` in a fresh terminal, the user-only DACL on the store and paths containing spaces. Record any SmartScreen unknown-publisher warning. Exercise all three harnesses on real Windows before considering promotion. |

- [ ] Run `agenthub --version`, `agenthub init` twice and `agenthub doctor`. Expect a missing-store warning until a fixture credential exists. Save a disposable value through stdin with `agenthub secret set fixture/TOKEN` and rerun doctor. Check that no test value appears in output.
- [ ] Launch `agenthub ui` in the default browser. Check the loopback origin and inspect Network while loading and reloading. Expect zero external requests. Check the six screens in both themes, including import, sync review and eject. Close the last tab and verify shutdown.
- [ ] Inspect all marks in the delivered UI and review the SVG paths, icon imports and built assets. Require neutral monograms and generic icons with zero third-party vendor trademark SVGs. Exclude design-only mockups from the shipment.
- [ ] With fixture servers, review `agenthub sync --dry-run`, apply changes and check `agenthub status`. Verify the entries with `claude mcp get fixture`, `codex mcp list --json` and `agy mcp list`. Repeat after upgrading the binary and confirm the command paths remain usable. Roll back and discard the test account.

## Owner release and verification

- [ ] After approval, release the reviewed commit with its matching version tag. v0.1 is unsigned at zero signing cost. Apple silicon retains linker ad-hoc signing. Confirm GitHub created provenance for every asset, including `SHA256SUMS`.
- [ ] In an empty directory, verify the released bytes before extracting or executing anything. Stop on any failure. Use the [PowerShell verification steps](../README.md#verify-before-installing) on Windows Beta.

```sh
set -e
gh release download v0.1.0 --repo risyadul/agenthub
for file in SHA256SUMS install.sh install.ps1 agenthub.rb agenthub-*.tar.gz agenthub-*.zip; do
  gh attestation verify "$file" --repo risyadul/agenthub --source-ref refs/tags/v0.1.0 \
    --signer-workflow risyadul/agenthub/.github/workflows/release.yml
done
if [ "$(uname)" = Darwin ]; then shasum -a 256 -c SHA256SUMS; else sha256sum --check SHA256SUMS; fi
```

- [ ] Check the four archive URLs and hashes in `Formula/agenthub.rb` against the attested formula. Confirm `brew install risyadul/tap/agenthub` and repeat the installer checks against GitHub. If the tap step skipped, keep that channel marked pending.

## Optional signing after v0.1

The workflow excludes all v0.1 tags even if credentials exist. Later releases require `ENABLE_RELEASE_SIGNING=true` and a matching tag push. Each hook skips when its primary secret is absent. Validate both paths separately before announcing signed builds.

- For Apple Developer ID, configure the base64 PKCS#12 secret `APPLE_CERTIFICATE`, secrets `APPLE_CERTIFICATE_PASSWORD`, `APPLE_ID`, `APPLE_APP_PASSWORD` and variables `APPLE_IDENTITY`, `APPLE_TEAM_ID`. Check the temporary keychain, hardened runtime signature and accepted `notarytool` result.
- For SignPath Foundation, configure the approved `agenthub` project, `release-signing` policy, `SIGNPATH_ORGANIZATION_ID` variable and `SIGNPATH_API_TOKEN` secret. Confirm the returned executable passes Authenticode verification before packaging.

## Local evidence · 2026-12-21

The rehearsal used the integrated six-screen Relay stack at `f0236dff`. The browser tests used disposable profiles and synthetic harness data.

| Check | Observed result |
| --- | --- |
| macOS 27.2.1 arm64 | The stripped binary was 8,152,208 bytes. Direct and local shell installs reported `agenthub 0.1.0`, clean doctor after fixture setup and HTTP 200 with 417 bytes of Relay HTML. |
| Offline Linux arm64 | Colima ran with networking disabled and executable tmpfs at `/build` and `/tmp`. Rust 1.94.1 built a stripped, statically linked musl binary of 8,073,240 bytes. The direct smoke and Alpine loopback installation passed version, initialized doctor and Relay HTTP 200 checks. |
| Packaging | cargo-dist 0.34.0 packaged the two real arm64 binaries and four fixtures for Intel macOS, x86_64 Linux and both Windows Beta targets. Nine checksums passed on macOS and Linux. Ruby and shell syntax passed. A corrupted macOS archive and a 15,000,001-byte file were rejected. |
| Embedded dashboard | Chromium passed 48 axe scans across six screens, two themes and four widths. Keyboard navigation, 296 hover checks and 37 browser tests passed. No external requests, vendor logos or canary leaks were detected. |
| Icon audit | Reviewed `Art.tsx`, 29 distinct generic Lucide icons across eight files and the built assets. The bundle contained the neutral CL, CX and AG monograms. No external image assets or vendor trademark SVGs were found. |

**Pending owner release** includes hosted six-target builds and installer checks, native Windows Beta, real-machine testing with all three harnesses, physical Linux desktop testing, browser quarantine and SmartScreen checks, tag publication, live attestations and Homebrew installation. No release or tap was published during this rehearsal.
