# AgentHub

AgentHub is a CLI and local Relay dashboard for managing MCP servers and skills across Claude Code, Codex and Antigravity. Define a server once, choose its harnesses and review changes before syncing.

## Installing v0.1

Development is in progress. These commands apply once the owner publishes [v0.1.0 on GitHub Releases](https://github.com/risyadul/agenthub/releases). There is no crates.io release.

| Platform | arm64 and x86_64 |
| --- | --- |
| macOS | `brew install risyadul/tap/agenthub` when the tap is available, or `install.sh` |
| Linux | Static musl binaries via `install.sh` or the same Homebrew tap |
| **Windows Beta** | `install.ps1` or a standalone MSVC ZIP |

v0.1 is unsigned. On macOS, Homebrew and shell downloads typically avoid browser quarantine. Browser downloads may carry `com.apple.quarantine` and Gatekeeper may block them. Managed devices can restrict any installation method. On Windows, SmartScreen may warn about an unknown publisher. Follow local device policy.

### Verify before installing

Use an empty directory and an authenticated GitHub CLI. Check GitHub Artifact Attestations for the checksum list and installer, then compare the downloaded files with `SHA256SUMS`. Stop on any failure.

```sh
set -e
gh release download v0.1.0 --repo risyadul/agenthub
gh attestation verify SHA256SUMS --repo risyadul/agenthub --source-ref refs/tags/v0.1.0
gh attestation verify install.sh --repo risyadul/agenthub --source-ref refs/tags/v0.1.0
if [ "$(uname)" = Darwin ]; then shasum -a 256 -c SHA256SUMS; else sha256sum --check SHA256SUMS; fi
AGENTHUB_DOWNLOAD_URL="file://$PWD" sh install.sh
"$HOME/.local/bin/agenthub" --version
```

For manual extraction, verify the selected archive too. For example, run `gh attestation verify agenthub-aarch64-apple-darwin.tar.gz --repo risyadul/agenthub --source-ref refs/tags/v0.1.0`.

**Windows Beta** users can run these commands in PowerShell 7. The installer checks the ZIP against its embedded SHA-256 before extraction.

```powershell
gh release download v0.1.0 --repo risyadul/agenthub
if ($LASTEXITCODE) { throw "Download failed" }
foreach ($file in 'SHA256SUMS', 'install.ps1') {
    gh attestation verify $file --repo risyadul/agenthub --source-ref refs/tags/v0.1.0
    if ($LASTEXITCODE) { throw "Attestation failed for $file" }
}
foreach ($line in Get-Content SHA256SUMS) {
    $hash, $file = $line -split '  ', 2
    if ((Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash -ne $hash) { throw $file }
}
.\install.ps1
& "$env:LOCALAPPDATA\Programs\agenthub\agenthub.exe" --version
```

Open a new terminal and run `agenthub init`, `agenthub doctor` and `agenthub ui`. Doctor can flag a missing secret store until you save your first credential.

## Project documents

- [Release checklist and local test record](docs/release-checklist.md)
- [Product plan](docs/plan/product-plan.md) and [architecture](docs/plan/architecture.md)
- [Six-screen Relay mockup](docs/mockups/directions/) with fictional data
- [Research](docs/research/) on harness schemas, earlier proposals and comparisons
