# v0.1 MVP Task Breakdown: Vertical Slices (`docs/plan/mvp-tasks.md`)

**Project & Repository:** **AgentHub** (`agenthub`) · `https://github.com/risyadul/agenthub`
**Target Release:** `v0.1.0` (Unsigned `$0` binaries with `SHA256SUMS` + GitHub Artifact Attestations)
**OS Support in v0.1:** macOS & Linux (Supported), Windows (Beta — compiled and unit/fixture tested in CI on every PR)
**Launch Harnesses:** Claude Code, OpenAI Codex, Google Antigravity
**Architecture Approach:** **15 focused vertical-slice PRs** plus **2 parallel non-gating hardware/OS spikes**. Oversized subsystems (core CAS/schema vs. Claude sync CLI, local `0600` secret store vs. runtime shims/plugin matching, and `adopt` vs. `eject`) are split into coherent reviewable slices, delivering a working end-to-end `agenthub sync` / `status` / `rollback` CLI tool by **PR 3** and the approved **Relay 6-screen dashboard** (`agenthub ui`) across **PRs 12–14**.

---

## Dependency Order & Vertical-Slice Flow

```mermaid
flowchart TD
    subgraph Spikes["Parallel Non-Gating Spikes (Do Not Block PRs 1-3)"]
        SA["Spike A: Antigravity 3-Surface Skill Symlink Loader & Recovery Files"]
        SB["Spike B: Real-Windows 3-Harness Junctions & Helper Quoting"]
    end

    PR1["PR 1: Workspace Scaffold, agenthub Split Config/Data Paths, 3-OS CI & Nightly Contract Skeleton"]
    PR2["PR 2: Hub Config Schema, Universal Output Redactor & Mode/ACL-Preserving CAS File Writer"]
    PR3["PR 3: State Ledger, Store-Reference Journals, Claude Code MCP Adapter & First Usable CLI Slice"]
    PR4["PR 4: OpenAI Codex MCP Adapter (toml_edit, Version/Profile Gating & App-Mutable enabled)"]
    PR5["PR 5: Google Antigravity MCP Adapter (Strict RFC 8259 JSON, realpath() & disabled Subfield)"]
    PR6["PR 6: Cross-OS Skill Linker, Orthogonal Policies (manual_only / hide_from_menu) & Read-Only External Mounts"]
    PR7["PR 7: Local 0600 Secret Store (secrets.json + env://), secret CLI & Applied Runtime Snapshot"]
    PR8["PR 8: Exact Plugin Endpoint Matcher, run-mcp & mcp-headers Shims (Sanitized-Env Resolution & Plugin Exclusion)"]
    PR9["PR 9: Exact-Name Importer (adopt: secrets.json Extraction, Arg/URL Quarantine & Skill Dedupe)"]
    PR10["PR 10: Clean Uninstall / Detach (eject Command with Unified Secret Placeholder Policies)"]
    PR11["PR 11: doctor Essentials, secrets.json Integrity & Three-Harness Legacy Plaintext Backup Scanner"]
    PR12["PR 12: Localhost HTTP Server, Default-Browser 0600 Bootstrap Auth, Auto-Shutdown & Relay Overview UI"]
    PR13["PR 13: Relay Dashboard MCP, Skills & First-Run Import Views (Write-Only secrets.json & Dual Policies)"]
    PR14["PR 14: Relay Sync Review Diff, Collision Resolver, Restart Guidance, Eject Dialog & Playwright E2E"]
    PR15["PR 15: Unsigned v0.1 Release Automation (cargo-dist, Attestations, Installers, Homebrew Tap) & Optional Post-v0.1 Signing Hooks"]

    PR1 --> PR2
    PR2 --> PR3
    PR3 --> PR4
    PR3 --> PR5
    PR4 --> PR6
    PR5 --> PR6
    SA -.->|informs link tier & recovery scan| PR6
    SB -.->|informs junctions & quoting| PR6
    PR4 --> PR7
    PR5 --> PR7
    PR7 --> PR8
    SB -.->|informs helper quoting| PR8
    PR6 --> PR9
    PR8 --> PR9
    PR8 --> PR10
    PR9 --> PR10
    PR10 --> PR11
    PR11 --> PR12
    PR12 --> PR13
    PR13 --> PR14
    PR14 --> PR15
```

---

## Parallel Hardware / OS Verification Spikes (Non-Gating on PRs 1–3)

### Spike A: Antigravity Global Skill Symlink Discovery Across 3 Surfaces
- **Goal:** Empirically test whether `agy` CLI (`1.5.32+`), Antigravity Desktop App (`2.42+`), and Standalone IDE (`2.10+`) discover, preload, live-reload, and honor `disable-slash-command: true` + `skills.json` `exclude` on symlinked child skill directories inside `~/.gemini/config/skills/<name>`, and confirm when Antigravity writes `*.recovery` vs `.bak*` files.
- **Deliverable:** `docs/adapters/spike-antigravity-symlinks.md` + repeatable test script `scripts/spikes/verify-agy-symlinks.sh`; sets `AntigravityAdapter::skill_link_tier()` before PR 6 merges (`Symlink` if all 3 surfaces pass, `ManagedCopy` if any surface skips symlinked subdirectories).

### Spike B: Real-Windows 3-Harness NTFS Junctions & Shell Helper Quoting (Windows Beta)
- **Goal:** On a real Windows 11 workstation (non-admin account without Developer Mode), test NTFS directory junctions (`IO_REPARSE_TAG_MOUNT_POINT`) for `~/.claude/skills`, `~/.agents/skills`, and `~/.gemini/config/skills`, verify exact `%USERPROFILE%` config paths across all three harnesses, confirm `[mcp_servers.<id>].enabled` toggle behavior across Codex CLI and Desktop, and verify `headersHelper` / `http_headers_helper` quoting when the `agenthub.exe` path contains spaces (`C:\Users\Jane Doe\AppData\Local\Programs\agenthub\agenthub.exe`). Exercise both `run-mcp` and `mcp-headers` with spaces in the executable and canonical `--data-dir` paths. Verify exact argument boundaries through argv and the applicable Windows shell.
- **Deliverable:** `docs/adapters/spike-windows-beta.md` + `scripts/spikes/verify-windows.ps1`; feeds Windows quoting rules into PRs 6 and 8.

---

## PR 1: Workspace Scaffold, `agenthub` Split Config/Data Paths, 3-OS CI & Nightly Contract Skeleton

- **Depends on:** None
- **Scope:**
  - Initialize Cargo workspace (`hub-core`, `hub-secrets`, `hub-adapters`, `hub-server`, and `hub-cli` compiling the `agenthub` binary) and crate-local `crates/hub-server/build.rs` (creates debug stub `ui-dist/index.html` when UI isn't built; requires real `ui-dist/index.html` in release builds).
  - Implement OS-aware `HostPaths` separating Git-trackable `ConfigDir` (`~/.config/agenthub/` on macOS/Linux, `%APPDATA%\agenthub\config\` on Windows) from local `DataDir` (`~/Library/Application Support/agenthub/` on macOS, `~/.local/share/agenthub/` on Linux, `%LOCALAPPDATA%\agenthub\` on Windows; `0700` POSIX permissions / Current-User-SID Windows DACL). Keep isolated test overrides (`HostEnv::isolated(temp_dir)`). On Linux ignore empty or relative `XDG_DATA_HOME` / `XDG_CONFIG_HOME`. If Unix `HOME` is unavailable, require an absolute home from `getpwuid_r(geteuid())` or fail closed. If Windows `LOCALAPPDATA` is missing, require `SHGetKnownFolderPath(FOLDERID_LocalAppData)` or fail closed.
  - Before creating directories or writing any `DataDir` file, compare resolved roots and destinations by path component. Use `realpath()` on existing paths or on the nearest existing ancestor plus normalized remaining segments. Refuse `DataDir == ConfigDir`, `DataDir` nested beneath `ConfigDir`, or an actual destination (including `secrets.json`) inside `ConfigDir` with `Error::UnsafeDataDirOverlap`. Expose a validated canonical path for `--data-dir` and reject empty, relative or overlapping explicit arguments without fallback.
  - Configure `.github/workflows/ci.yml` (`macos-latest`, `ubuntu-latest`, `windows-latest`) running `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`, and `gitleaks`.
  - Add `.github/workflows/nightly-harness-contract.yml` skeleton (scheduled + `workflow_dispatch`) configured to install real `claude` and `codex` CLIs in an isolated `$HOME` and run non-spawning config parsers (`claude mcp get <id>`, `codex mcp list --json` — never `claude mcp list`, which spawns servers). Verify in PR 1 whether `agy` installs and executes `agy mcp list` headlessly in CI without interactive sign-in; enable `agy mcp list` in CI if headless-capable, otherwise document the mandatory local `agy mcp list` release verification step in `docs/release-checklist.md`.
- **Files / Modules:**
  - `Cargo.toml`, `rust-toolchain.toml`, `.github/workflows/{ci.yml,nightly-harness-contract.yml}`
  - `crates/hub-core/src/{lib.rs,paths.rs,permissions.rs}`, `crates/hub-server/build.rs`, `crates/hub-cli/src/main.rs`, `docs/release-checklist.md`
- **Headless Verification (3-OS CI):**
  - Path resolution unit tests under mocked `HOME`, stripped `HOME` (Unix `getpwuid_r` fallback), `USERPROFILE`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `APPDATA`, `LOCALAPPDATA`, and `CODEX_HOME`. Exercise empty/relative XDG overrides, absent Unix user records, Windows known-folder success and failure, and invalid explicit `--data-dir` inputs.
  - Equal-root, nested-root and symlinked-root fixtures (including a missing leaf under a linked ancestor) must yield `Error::UnsafeDataDirOverlap` and zero writes inside `ConfigDir`, including locks and temp files.
  - Directory mode/ACL tests verifying `0700` on macOS/Linux and Current-User-SID DACL on Windows.

---

## PR 2: Hub Config Schema, Universal Output Redactor & Mode/ACL-Preserving CAS File Writer

- **Depends on:** PR 1
- **Scope:**
  - Parse `hub.toml` and `mcp.toml` (`schema_version = 1`, fail-closed on higher versions, `toml_edit` comment preservation, case-insensitive server/skill ID validation `^[a-zA-Z0-9_-]{1,64}$`, `SecretUri` syntax validation for `secret://<server>/<key>` and `env://<VAR_NAME>`, and `auth = "oauth"` native per-harness OAuth passthrough).
  - Implement `hub-core::redact` (**Universal Structural Redactor**) masking **all** `env` values, `headers` values, URL `userinfo`/query params, DSN passwords, and secret CLI flags (`--api-key`, `--token`, `--password`, `sk-*`, `ghp_*`, `Bearer`) across managed and unmanaged config representations before any diff or status output is formatted.
  - Implement `<data_dir>/process.lock` (`flock` / `LockFileEx`) and `CasFileWriter`: resolves `fs::canonicalize()` (`realpath`), opens sibling `.agenthub-tmp-<pid>-<rand>` temp files with `0600`, copies existing file `st_mode` + `xattr` on Unix / preserves DACL via `ReplaceFileW` on Windows, sweeps stale dead-PID `.agenthub-tmp-*` files, performs pre-rename CAS hash check, and executes immediate post-apply verification read. The explicit plaintext paths in PR 10 override permission preservation.
- **Files / Modules:**
  - `crates/hub-core/src/{config/*,redact.rs,fs/cas_writer.rs,fs/lock.rs}`
- **Headless Verification (3-OS CI):**
  - Unit & stress tests verifying `0600` file mode preservation across atomic rewrites, symlink target preservation, concurrent background writer CAS retry, stale `.agenthub-tmp-*` cleanup, and pre-existing unmanaged plaintext redaction across `env`, `headers`, `--api-key` args, DSNs, and `?api_key=` URLs.

---

## PR 3: State Ledger, Store-Reference Journals, Claude Code MCP Adapter & First Usable CLI Slice (`init`, `status`, `sync`, `rollback`)

- **Depends on:** PR 2
- **Scope:**
  - Implement `<data_dir>/state.json` per-key ownership ledger (including `REMOVED_BY_HARNESS_APP` vs `MODIFIED_OUTSIDE_HUB` drift classification) and `<data_dir>/backups/<tx_id>.journal.json` (`0600` inverse structural journal with `20`-transaction / `30`-day retention pruning).
  - Define `HarnessAdapter` trait (with version gating, unknown file-shape refusal, and `app_mutable_subfields`) and implement **`ClaudeAdapter`** for non-secret STDIO & Streamable HTTP MCP servers (including native `auth = "oauth"` passthrough) in `~/.claude.json` (`"type": "http"`, ms timeouts, preserving all ~70 sibling keys and indentation via semantic JSON map round-trip).
  - Wire `agenthub init`, `agenthub status [--json]`, `agenthub sync [--dry-run]`, and `agenthub rollback [--prune]`, including `FIRST_SYNC_COLLISION` blocking (`takeover | rename | exclude`) and post-sync **Restart Needed** CLI notices.
- **Files / Modules:**
  - `crates/hub-core/src/{state/*,planner/*}`
  - `crates/hub-adapters/src/{traits.rs,claude.rs}`
  - `crates/hub-cli/src/commands/{init.rs,status.rs,sync.rs,rollback.rs}`
- **Headless Verification (3-OS CI + Nightly Contract):**
  - End-to-end CLI tests (`init -> sync --dry-run -> sync -> status [exit 0] -> rollback`) against a 74-key synthetic `.claude.json` with `0600` mode, asserting semantic preservation of all 72 unmanaged settings, collision blocking (`exit 2`), and unknown-shape refusal.
  - Nightly contract job enables `claude mcp get <id>` verification against generated `.claude.json`.

---

## PR 4: OpenAI Codex MCP Adapter (`toml_edit`, Version/Profile Gating & App-Mutable `enabled`)

- **Depends on:** PR 3
- **Scope:**
  - Implement **`CodexAdapter`** targeting `$CODEX_HOME/config.toml` via `toml_edit` CST patching:
    - Preserves all comments, `[features]`, `[plugins]`, `[marketplaces]`, `[projects]`, `[profiles.*]`, and `[mcp_servers.<id>.tools.<tool_name>]` subtables.
    - Marks `node_repl` as `AppManaged` (never touched by sync/rollback).
    - Declares `enabled` as an `app_mutable_subfield` (preserving user toggles across syncs and excluding `enabled` from drift hashes).
    - Gates fields by detected `codex-cli` version, refuses malformed `[mcp_servers]` non-table shapes, and warns if `$CODEX_HOME/<profile>.config.toml` overrides a managed server key.
- **Files / Modules:**
  - `crates/hub-adapters/src/codex.rs`, `crates/hub-adapters/tests/fixtures/codex/*`
- **Headless Verification (3-OS CI + Nightly Contract):**
  - Golden CST round-trip tests proving inline `#` comments, `node_repl`, `[profiles.work]`, and `enabled = false` survive repeated `sync` and `rollback` cycles.
  - Nightly contract job adds `codex mcp list --json` verification.

---

## PR 5: Google Antigravity MCP Adapter (Strict RFC 8259 JSON, `realpath()` & `disabled` Subfield)

- **Depends on:** PR 3
- **Scope:**
  - Implement **`AntigravityAdapter`** targeting `~/.gemini/config/mcp_config.json` (resolving `~/.gemini/antigravity/mcp_config.json` migration symlinks via `realpath()`):
    - Leniently strips any legacy `//` comments on read (with a one-time notice) and **always emits strict RFC 8259 JSON** (no comments, no trailing commas).
    - Emits `"serverUrl"` and `"timeoutSeconds"` on Streamable HTTP entries, omitting `"type"` and empty `"args"` / `"env"`.
    - Declares `"disabled"` as an `app_mutable_subfield` so toggling a server in Antigravity's `/mcp` UI does not trigger false drift.
    - Skips HTTP servers that declare `secret_headers` in v0.1 with an explicit `SKIPPED_NO_HEADERS_HELPER` notice (never writing plaintext headers to `mcp_config.json` or `.bak`).
- **Files / Modules:**
  - `crates/hub-adapters/src/antigravity.rs`, `crates/hub-adapters/tests/fixtures/antigravity/*`
- **Headless Verification (3-OS CI + Nightly Contract):**
  - Strict `serde_json::from_str` validation on all emitted output, migration symlink survival test, `disabled: true` preservation test, and secret-header HTTP skip test.
  - Run `agy mcp list` in nightly CI if headless-capable. Otherwise require a local pass in `docs/release-checklist.md` before release.

---

## PR 6: Cross-OS Skill Linker, Orthogonal Policies (`manual_only` / `hide_from_menu`) & Read-Only External Mounts

- **Depends on:** PR 4, PR 5 (informed by Spikes A & B)
- **Scope:**
  - Implement deterministic v2 LF-normalized directory tree SHA-256 hashing and case-insensitive skill name validation.
  - Implement the 3-tier cross-OS skill linker (`symlink_dir` -> Windows NTFS `junction` on `os error 1314` with safe `RemoveDirectoryW` unlinking -> hash-tracked `managed_copy` fallback) across `~/.claude/skills/`, `~/.agents/skills/`, and `~/.gemini/config/skills/`, plus key-scoped management of `~/.gemini/config/skills.json` `exclude` and Codex `[[skills.config]]`.
  - Implement the two orthogonal policies on hub-owned `skills/<name>/`:
    - `manual_only`: Claude `disable-model-invocation: true` + Codex `agents/openai.yaml` `policy.allow_implicit_invocation: false` + Antigravity lossiness warning.
    - `hide_from_menu`: Claude `user-invocable: false` + Antigravity `disable-slash-command: true` + Codex lossiness warning.
  - Link `[[skills.external_sources]]` mounts strictly read-only (`0` writes to external folders; derived wrapper directories deferred to v0.2, emitting a clear lossiness notice when `manual_only` or `hide_from_menu` is configured on an external mount in v0.1).
- **Files / Modules:**
  - `crates/hub-core/src/skills/{tree_hash.rs,linker.rs,policies.rs}`
  - Skill planning hooks in `claude.rs`, `codex.rs`, `antigravity.rs`
- **Headless Verification (3-OS CI):**
  - All 7 harness-subset combinations tested on macOS, Linux, and Windows (including Windows NTFS junction create + safe unlink ensuring target files survive, and CRLF-vs-LF hash identity).
  - External mount test proving zero mtime/byte changes inside external directories and asserting lossiness notices when policy overrides target external mounts.

---

## PR 7: Local `0600` Secret Store (`<data_dir>/secrets.json` + `env://`), `agenthub secret` CLI & Applied Runtime Snapshot

- **Depends on:** PR 4, PR 5
- **Scope:**
  - Implement `hub-secrets` with **`FileSecretStore` (`<data_dir>/secrets.json`)** (`0700` parent `<data_dir>`, `0600` POSIX permissions / Current-User-SID Windows DACL, strictly outside Git-trackable `ConfigDir`, atomic writes via `CasFileWriter` + `<data_dir>/process.lock`, fail-closed permission verification before every read/write) backing `secret://<server>/<key>` and `secret://backup/<tx_id>/<harness>/<server>/<key>`, alongside **`EnvSecretStore` (`env://<VAR_NAME>`)** and `InMemoryMockStore` for unit tests (no OS Keychain, `vault.age`, or `op://` in v0.1).
  - Wire `agenthub secret set|list|delete` (stdin/hidden TTY input; never prints values; fails closed with `Error::InsecureSecretStorePermissions` if `0600` / Current-User-SID DACL cannot be enforced on `<data_dir>/secrets.json`).
  - Apply the PR 1 guard before opening the store or creating locks, snapshots or temp files. Recheck the actual resolved `secrets.json` destination before each operation. Reject redirection outside `DataDir` and any overlap with `ConfigDir`.
  - During `sync`, `adopt` and `rollback`, write `<data_dir>/applied-mcp.json` (`0600` / user-SID DACL) with `canonical_data_dir`, `canonical_config_dir`, the validated runtime spec and only `SecretUri` references for credentials. Fail closed on missing or empty `env://<VAR>` during resolution.
  - Wire rollback journal pruning (`state::prune_journals`) to delete `secret://backup/<tx_id>/...` entries from `<data_dir>/secrets.json` when old journals expire, and enforce fail-closed refusal of secret-bearing `takeover` if `0600` / user-SID DACL cannot be enforced on `<data_dir>/secrets.json`.
- **Files / Modules:**
  - `crates/hub-secrets/src/{lib.rs,uri.rs,file_store.rs,env_store.rs}`
  - `crates/hub-core/src/state/applied_snapshot.rs`
  - `crates/hub-cli/src/commands/secret.rs`
- **Headless Verification (3-OS CI):**
  - Unit tests verifying `secrets.json` and `applied-mcp.json` `0600` / Current-User-SID DACL enforcement, fail-closed refusal when world/group-readable permissions are injected, zero secret values in `ConfigDir`, `applied-mcp.json`, or `backups/`, journal-prune deletion of `secret://backup/<tx_id>/...` entries from `secrets.json`, and correct snapshot roots even when launch-time home variables differ.
  - Exercise `secret set` and snapshot writes with equal, nested and symlinked roots, a linked ancestor of a new directory, and an otherwise safe root with `secrets.json` linked into `ConfigDir`. Assert `Error::UnsafeDataDirOverlap` and zero writes inside `ConfigDir` in every case.

---

## PR 8: Exact Plugin Endpoint Matcher, `agenthub run-mcp` & `agenthub mcp-headers` Shims

- **Depends on:** PR 7 (informed by Spike B)
- **Scope:**
  - Implement vendor-accurate plugin endpoint matcher (`hub-core::plugins`): preserves URL path, query string, userinfo, and non-default port per Claude `mcp.md` rules, detects enabled plugins across Claude, Codex, and Antigravity, and **excludes plugin-covered harnesses by default** (explicitly catching the case where `agenthub run-mcp <id> --data-dir <canonical_data_dir>` changes the STDIO command string and would otherwise cause Claude Code to run both the plugin server and wrapped server simultaneously).
  - Implement `agenthub run-mcp <id> --data-dir <canonical_data_dir>` (`execvp` on Unix; kill-on-close Job Object on Windows; reads `<data_dir>/applied-mcp.json` exclusively and resolves `secret://` from `<data_dir>/secrets.json` + `env://` from process env; supports `secret_env` only — `secret_args` deferred to v0.2) and `agenthub mcp-headers <id> --data-dir <canonical_data_dir>` (`headersHelper` / `http_headers_helper`).
  - Bind both emitted commands to the validated sync-time `DataDir`. Use separate argv elements for STDIO and OS-specific shell quoting for helper strings (Spike B). Require a non-empty absolute canonical `--data-dir` at launch. Check the PR 1 guard against current and recorded `ConfigDir`, and match the flag and resolved root to `canonical_data_dir` in that root’s `applied-mcp.json`. Refuse missing or mismatched metadata and redirected files before reading credentials. Never try a different store.
  - `CodexAdapter` forwards only required `env://` names through `env_vars` and `http_headers_helper_env_vars`. A missing or empty required value fails closed before spawning a child or emitting any headers.
  - Record non-failing cold-start latency benchmarks in CI job summary.
- **Files / Modules:**
  - `crates/hub-core/src/{plugins.rs,win_job.rs}`
  - `crates/hub-cli/src/commands/{run_mcp.rs,mcp_headers.rs}`
  - `crates/hub-adapters/src/{codex.rs,claude.rs,antigravity.rs}` and adapter fixtures in `crates/hub-adapters/tests/fixtures/{codex,claude,antigravity}/`
- **Headless Verification (3-OS CI):**
  - Golden fixture test for **`run-mcp`-wrapped STDIO server vs enabled Claude plugin**, asserting Claude is excluded by default rather than double-spawning.
  - Test proving unapplied edits in `mcp.toml` do **not** affect `run-mcp` until `sync` updates `applied-mcp.json`.
  - On macOS, headless Linux and Windows, sync to a custom root with spaces. Place a decoy snapshot and store with the same server ID and distinct canaries in the default home. Execute both emitted `run-mcp` and `mcp-headers` commands under changed home variables and again under `env_clear()` with only allowlisted variables. Assert the child environment and header map use the sync-time canary and never the decoy.
  - For both commands test missing, empty, relative and overlapping `--data-dir`, mismatched snapshot roots, and unset or empty `env://<VAR>`. Require failure, zero child launches and no header output.

---

## PR 9: Exact-Name Importer (`agenthub adopt`: `secrets.json` Extraction, Arg/URL Quarantine & Skill Dedupe)

- **Depends on:** PR 6, PR 8
- **Scope:**
  - Implement `agenthub adopt [--dry-run]`:
    - Groups existing MCP servers by **exact server name** across harnesses, preserves their current target harnesses (including native `auth = "oauth"` passthrough entries), and uses `hub-core::plugins` (from PR 8) to flag/exclude plugin-covered duplicates.
    - Skips `AppManaged` entries (`node_repl`, `.system/`, `synced/`) by default.
    - Scans `env`, `headers`, `args`, and `url` for secrets: moves `env`/`headers` secrets into `<data_dir>/secrets.json` (`0600` / user-SID DACL) *first* (working out of the box on headless Linux and WSL as well as macOS and Windows; failing closed if `0600` / user-SID DACL cannot be enforced; storing only `secret://<server>/<key>` in `mcp.toml` and `secret://backup/<tx_id>/...` in rollback journals; printing credential rotation advice), and **leaves servers with inline URL/arg secrets unmanaged** with an explicit migration warning.
    - Merges byte-identical skill copies (18 in baseline audit), presents diffs for drifted `SKILL.md` copies (9 in baseline audit), registers external mounts by reference, and queues dangling symlinks (12 in baseline audit) for safe cleanup.
- **Files / Modules:**
  - `crates/hub-core/src/adopt/*`, `crates/hub-cli/src/commands/adopt.rs`
- **Headless Verification (3-OS CI):**
  - Full sandbox workstation test (including headless Linux container) verifying `adopt` leaves `node_repl` and inline `?api_key=` / `--api-key` servers untouched in place, flags plugin-covered servers, and extracts `env`/`headers` secrets into `0600` `<data_dir>/secrets.json` with zero plaintext in `ConfigDir`, `applied-mcp.json`, or `DataDir/backups/`. Assert unmanaged inline-secret entries retain their original bytes and no canary is copied into newly emitted harness entries or CLI diffs.

---

## PR 10: Clean Uninstall / Detach (`agenthub eject` Command with Unified Secret Placeholder Policies)

- **Depends on:** PR 8, PR 9
- **Scope:**
  - Implement `agenthub eject [<server> | --all]` (`--secrets env-placeholders | omit | materialize-plaintext`, `--antigravity-inherit-env`, `--copy-skills`), rewriting managed entries back to standalone native harness configs and clearing ownership in `state.json`.
  - Unify placeholder semantics and warnings: `--secrets env-placeholders` emits `"${VAR}"` on Claude, `env_vars = ["VAR"]` / `env_http_headers` on Codex, and either omits secret `env` (with `--antigravity-inherit-env` on STDIO) or writes `"<SET_IN_MCP_CONFIG>"` on Antigravity, while printing a clear warning that `${VAR}` / inherited variables work only when `VAR` exists in the harness process environment (including GUI launch environment caveats).
  - Ordinary `sync`, `adopt`, `status` and `ui` flows emit no plaintext secrets into harness files. Require explicit confirmation and a backup warning for `agenthub eject --secrets materialize-plaintext` or `agenthub rollback` with re-materialization of a plaintext takeover. Only materialize `secret://` values from `<data_dir>/secrets.json` (including rollback backup references). Preserve `env://` as native environment references or inheritance and refuse unsupported bindings. Never persist ambient shell values.
  - Override mode preservation for both exceptions. Tighten the existing target and restrict the temp file to `0600` on Unix or a Current-User-SID DACL on Windows before writing any plaintext. Fail closed if enforcement or secure replacement is unavailable.
- **Files / Modules:**
  - `crates/hub-core/src/eject.rs`, `crates/hub-cli/src/commands/eject.rs`, `crates/hub-core/src/fs/cas_writer.rs`, `crates/hub-cli/src/commands/rollback.rs`
- **Headless Verification (3-OS CI):**
  - Round-trip `adopt -> sync -> eject --all --secrets env-placeholders` test across all 3 harnesses asserting valid native configs, zero `agenthub` binary references, and zero plaintext secrets written.
  - For eject and takeover rollback, start with `0644` or a broad Windows DACL. Assert restricted access on target and temp file before the first plaintext write and after replacement. Deny permission changes or cancel confirmation and assert zero plaintext writes. Test mixed `secret://` and `env://` inputs, preserving native references with zero ambient canary bytes on disk.

---

## PR 11: `agenthub doctor` Essentials, `secrets.json` Integrity & Three-Harness Legacy Plaintext Backup Scanner

- **Depends on:** PR 10
- **Scope:**
  - Implement `agenthub doctor [--json]`:
    - `SKILL.md` required frontmatter + Antigravity 24,000-byte file cap check (token-budget estimation deferred to v0.2).
    - Broken/dangling symlink scan across all 5+ skill directories and `~/.gemini/antigravity/*` migration symlink integrity check.
    - Normalized GUI `PATH` binary existence check, **`<data_dir>` (`0700`) and `<data_dir>/secrets.json` (`0600` / Current-User-SID DACL) existence, permission/ACL, JSON schema, and `SecretUri` (`secret://` key presence + `env://` variable presence) integrity checks**, and Codex `omit_skill_descriptions` / `<profile>.config.toml` shadow hints.
    - Check active and journal `secret://backup/...` references. Emit an explicit unresolved-variable diagnostic for every unset or empty `env://<VAR>`.
    - **3-harness backup secret & permission scanner** covering Claude (`~/.claude.json.backup`, plus observed `.bak*` and `~/.claude/backups/*`), Codex (`config.toml.bak*`), and Antigravity (`mcp_config.json.bak*`, plus observed `*.recovery`) with explicit key-rotation advice.
- **Files / Modules:**
  - `crates/hub-core/src/doctor.rs`, `crates/hub-cli/src/commands/doctor.rs`
- **Headless Verification (3-OS CI):**
  - Test missing `secrets.json`, malformed `secrets.json`, missing active secret key, missing `secret://backup/...` reference, `0644` Unix mode, broad Windows DACL and unset `env://<VAR>`. Assert distinct, value-free diagnostics in CLI and JSON, including the unresolved variable name.
  - Cover oversized `SKILL.md`, dangling symlinks, profile shadows and simulated `.bak`/`.backup`/`*.recovery` files across all three harnesses, with no secret values in diagnostics.

---

## PR 12: Localhost HTTP Server (`127.0.0.1`), Default-Browser `0600` Bootstrap Auth, Background-Safe Auto-Shutdown & Relay Overview UI

- **Depends on:** PR 11
- **Scope:**
  - Scaffold `ui/` using the real **`shadcn` CLI on Base UI** (`shadcn init --base base`, `shadcn add` primitives), **React 19 + TypeScript + Vite + Tailwind CSS v4**, locally bundled **Plus Jakarta Sans + IBM Plex Mono** fonts, `pnpm-workspace.yaml` enforcing **`minimumReleaseAge: 10080` (7 days, zero exemptions)**, exact-pinned `pnpm-lock.yaml`, `ts-rs` generated API types, and `build.outDir = "../crates/hub-server/ui-dist"`.
  - Implement `crates/hub-server` (`axum` on `127.0.0.1:<port>`, all routes under `/api/v1/*`):
    - Strict `Host` check (`421`), zero cookies, `0600` local HTML bootstrap file (`<data_dir>/run/ui-open-<id>.html`, unlinked on exchange/30s TTL) launched explicitly via the OS **default `http`/`https` browser handler** (with `AGENTHUB_BROWSER` / `--browser <app|none>` and `--no-open` / `--print-token` support plus active-server reuse for second tabs).
    - `POST /api/v1/auth/exchange` -> per-tab port-scoped `sessionStorage` `Authorization: Bearer` token, `Origin` + `Sec-Fetch-Site: same-origin` checks, strict CSP, and background-tab-safe automatic shutdown (`30s` reload grace after explicit `pagehide` `POST /api/v1/auth/close` on last tab, `5m` missed-heartbeat grace tolerating background tab throttling, `15m` user-interaction idle timeout).
    - Read-only endpoints `GET /api/v1/overview` and `GET /api/v1/doctor` (piped through `hub-core::redact`) + the approved **Relay** shell & **Overview** screen ([`docs/mockups/directions/`](../mockups/directions/): sidebar inventory counts, pending sync lead card, selectable harness assignment rows, Light & Dark themes — **replacing real vendor brand logos from the mockup with neutral non-trademarked icons/monograms**).
- **Files / Modules:**
  - `ui/{.npmrc,pnpm-workspace.yaml,package.json,pnpm-lock.yaml,vite.config.ts,components.json,src/*}`
  - `crates/hub-server/src/{lib.rs,browser.rs,security.rs,lifecycle.rs,routes/overview.rs,dto.rs}`
  - `crates/hub-cli/src/commands/ui.rs`
- **Headless Verification (3-OS CI):**
  - Security adversarial suite: `Host: evil.attacker` -> `421`; cross-origin `Origin` / `Sec-Fetch-Site: cross-site` -> `403`; zero `Set-Cookie` headers; `0600` mode check and post-exchange deletion of `ui-open-*.html`; replay of bootstrap nonce -> `401`; explicit last-tab close (`30s`) vs background heartbeat (`5m`) timer unit tests; `pnpm install --frozen-lockfile` passing 7-day `minimumReleaseAge`; pre-existing unmanaged secret leak audit across `GET /api/v1/*`.

---

## PR 13: Relay Dashboard MCP, Skills & First-Run Import Views (Write-Only `secrets.json`, Dual Policies & Import Wizard)

- **Depends on:** PR 12
- **Scope:**
  - Add `/api/v1/mcp` (`GET/POST/PUT/DELETE`), `/api/v1/secrets` (`POST/DELETE`, strictly write-only into `<data_dir>/secrets.json`), `/api/v1/skills` (`GET/PATCH`), and `/api/v1/adopt` (`GET/POST`).
  - Build `shadcn/ui` (Base UI) views matching the approved **Relay 6-screen mockup** ([`docs/mockups/directions/`](../mockups/directions/), using neutral harness icons with zero vendor trademark SVGs):
    - **Relay Add/Edit MCP Server screen:** places harness targets beside connection fields so switching STDIO/HTTP transports or toggling `secret_headers` reflects target effects immediately; validates `^[a-zA-Z0-9_-]{1,64}$`; binds write-only `secret://` credentials into `<data_dir>/secrets.json` (or references `env://`); supports native per-harness OAuth passthrough (`auth = "oauth"`) in v0.1; displays plugin coverage notices and Antigravity v0.1 secret-header HTTP skip notices.
    - **Relay Skills screen:** per-harness toggles + independent **`Manual only`** (`manual_only`) and **`Hide from slash menu`** (`hide_from_menu`) switches once per skill, displaying effective per-harness behavior, unsupported-policy warnings, and read-only external skill limits.
    - **Relay First-Run Import screen:** zeroes navigation counts when uninitialized, groups discoveries by exact server name while preserving harness assignments, extracts `env`/`headers` secrets into `<data_dir>/secrets.json`, flags inline URL/arg secret entries as unmanaged, provides a copy chooser for drifted `SKILL.md` files, queues dangling symlink cleanup, and displays locked `node_repl`.
- **Files / Modules:**
  - `crates/hub-server/src/routes/{mcp.rs,secrets.rs,skills.rs,adopt.rs}`
  - `ui/src/views/{McpView.tsx,SkillsView.tsx,ImportView.tsx}`, `ui/src/components/ui/*`
- **Headless Verification (3-OS CI):**
  - API integration tests verifying `toml_edit` comment preservation on UI mutations, write-only `<data_dir>/secrets.json` `0600` persistence and zeroization, and zero secret bytes returned by any endpoint.

---

## PR 14: Relay Sync Review Diff, Collision Resolver, Restart Guidance, Eject Dialog & Playwright E2E

- **Depends on:** PR 13
- **Scope:**
  - Add `POST /api/v1/sync/preview`, `POST /api/v1/sync/apply`, `POST /api/v1/sync/rollback`, and `POST /api/v1/eject`.
  - Complete the remaining two views of the approved **Relay 6-screen mockup** ([`docs/mockups/directions/`](../mockups/directions/)):
    - **Relay Sync Review screen:** per-harness strict-JSON (no `//` comments inside JSON hunks) and TOML unified diffs with universal `<REDACTED>` masking, inline First-Sync Collision Resolver (rename alias, take over existing native entry while moving any plaintext env/header secrets to `<data_dir>/secrets.json`, or exclude harness), Rollback action, and post-sync **Restart Guidance** banner.
    - **Relay Eject Servers Confirmation Dialog:** previews native entries for a single server or all synced servers (excluding unsynced staged assignments), compares credential policies (`env-placeholders` default `"<SET_IN_MCP_CONFIG>"` / `${VAR}` / `env_vars`, `omit`, or explicit `materialize-plaintext` warning with confirmation reset when options change), and explains GUI launch environment caveats.
  - Add headless Playwright + `@axe-core/playwright` E2E test suite across all 6 Relay screens verifying Light & Dark WCAG 2.2 AA contrast (`>= 4.5:1` text, `>= 3.0:1` secondary button and `--input` control borders at rest and hover), `1440px` / `1024px` / `768px` / `390px` responsive layouts (zero horizontal overflow), keyboard navigation, zero outbound network calls, zero third-party vendor trademark logos, and zero canary secret leaks in the DOM.
- **Files / Modules:**
  - `crates/hub-server/src/routes/{sync.rs,eject.rs}`
  - `ui/src/views/{SyncView.tsx,EjectDialog.tsx}`, `ui/e2e/dashboard.spec.ts`
- **Headless Verification (3-OS CI):**
  - Full Playwright + axe-core E2E pass in CI across all 6 Relay screens (`0` accessibility violations, `0` console errors, `0` external requests).

---

## PR 15: Unsigned v0.1 Release Automation (`cargo-dist`, Attestations, `install.sh`, Windows Beta `install.ps1`, Homebrew Tap) & Optional Post-v0.1 Signing Hooks

- **Depends on:** PR 14
- **Scope:**
  - Configure `dist-workspace.toml` and `.github/workflows/release.yml` for `https://github.com/risyadul/agenthub` (**no `crates.io` publishing in v0.1**): builds `ui/` with `--frozen-lockfile` into `crates/hub-server/ui-dist/`, compiles 6 targets for `agenthub` (macOS `arm64`/`x86_64`, Linux `musl` `arm64`/`x86_64`, Windows Beta `msvc` `arm64`/`x86_64`), asserts stripped binary size `<= 15 MB`, ships **unsigned (`$0`) v0.1 binaries** (no macOS Keychain `CDHash` upgrade-reprompt problem since v0.1 uses `<data_dir>/secrets.json`) backed by **`SHA256SUMS` + GitHub Artifact Attestations (`gh attestation verify`)**, publishes `install.sh` and `install.ps1` (labeled Windows Beta), and updates `risyadul/homebrew-tap` (`brew install risyadul/tap/agenthub`).
  - Retain optional CI secret-gated hooks for post-v0.1 Apple Developer ID notarization (`APPLE_CERTIFICATE` / `notarytool`) and Windows SignPath Foundation signing, and document macOS Gatekeeper behavior honestly for manual browser downloads vs Homebrew/`install.sh` in `README.md` and `docs/release-checklist.md`.
  - Execute and record the manual real-machine dogfood checklist on macOS and Linux (plus Windows Beta notes), including confirming all shipped UI icons are neutral and vendor-logo-free.
- **Files / Modules:**
  - `dist-workspace.toml`, `.github/workflows/release.yml`, `docs/release-checklist.md`
- **Headless Verification (3-OS CI):**
  - Dry-run release build workflow on PR verifying embedded `ui-dist/` serving (`GET /` returns `200`), stripped `agenthub` binary `<= 15 MB`, `SHA256SUMS` generation, and installer smoke test running `agenthub --version` + `agenthub doctor` in clean containers/VMs.
