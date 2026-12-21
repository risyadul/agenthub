# Release checklist

## Required harness checks

- [ ] Confirm the [nightly contract](../.github/workflows/nightly-harness-contract.yml) passes for Claude Code, Codex and Antigravity. Record the CLI versions and run URL.
- [ ] **Run `agy mcp list` locally before every release.** Use a disposable profile with a synthetic `~/.gemini/config/mcp_config.json` fixture. Confirm the command succeeds and lists the expected server ID. Record the OS, CLI version and result. A missing CLI or failed check blocks release.

Keep the local check mandatory until the first successful hosted Ubuntu run. The [public installer](https://antigravity.google/cli/install.sh) provided a [Linux x64 manifest](https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests/linux_amd64.json). On 2026-12-20 a clean Ubuntu 24.04 ARM64 VM installed version 1.6.1 with a temporary home and no credentials. Both `agy --version` and `agy mcp list` exited 0 and the synthetic stdio server appeared as enabled. The nightly job repeats the check on `ubuntu-latest`.
