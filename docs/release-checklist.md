# Release checklist

## Required harness checks

- [ ] Confirm the [nightly contract](../.github/workflows/nightly-harness-contract.yml) passes for Claude Code and Codex. Record the CLI versions and run URL.
- [ ] **Run `agy mcp list` locally before every release.** Use a disposable profile with a synthetic `~/.gemini/config/mcp_config.json` fixture. Confirm the command succeeds and lists the expected server ID. Record the OS, CLI version and result. A missing CLI or failed check blocks release.

Keep the local Antigravity check mandatory until a clean CI runner can install the CLI and run the check without interactive sign-in.
