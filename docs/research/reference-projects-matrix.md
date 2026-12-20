# Reference Projects Source Audit & Matrix

**Audit Date:** 2026-12-18
**Methodology:** Each project below was inspected from its upstream Git repository (via shallow clone into a temporary directory outside the workspace, deleted immediately after audit) or unpacked directly from its published `crates.io` / `PyPI` / `npm` package archive. Existing projects are evaluated strictly as **design references** for building `agent-hub`, not candidates for adoption.

---

## 1. Master Comparison Matrix (Verified Facts)

| Project (Package / Repo) | Lang & License | Approach | Artifacts Covered | Scope | Antigravity Support | Secret Handling | Non-Clobber / Merge Safety | Drift Detection | Maturity (2026-12) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **`lidge-jun/agent-sync`** (`@bitkyc08/agent-sync` v0.1.9) | TypeScript (MIT) | Project skill symlinks + global MCP codegen + project doc copy | Skills (project), MCP (global), Instructions (project) | Mixed (skills/docs project-only; MCP global-only) | Partial & outdated (`~/.gemini/antigravity/mcp_config.json`, `.agent/skills`; stdio-only MCP) | Plaintext in `~/.agent-sync/mcp.json` | Unsafe: overwrites `mcpServers` and regex-strips Codex `[mcp_servers.*]` | None | Early prototype (4 stars, last push 2026-06) |
| **`agent-rules-sync`** (`dhruv-anand-aintech/agent-rules-sync`, PyPI v1.5.3) | Python (MIT) | Background daemon (`watchdog`) doing **bidirectional newest-mtime copy** | Rules, Skills, Settings, MCP, Shell history | Global user home | Broken path (`~/.gemini/antigravity-cli/plugins/agent-rules-sync-mcp/` is not read by App or CLI) | Plaintext copied across JSON files | Timestamped `.backups/`, but overwrites whole files based on `mtime` | Continuous `mtime` daemon (no read-only `status`/`doctor`) | Solo tool (PyPI v1.5.3, 2026-08) |
| **`agentsync-cli`** (`spyrae/agentsync`, PyPI v0.1.0) | Python (MIT) | One-way generator using **Claude Code files as source of truth** | Instructions, MCP (**no skills**) | Global + Project | Outdated path (`~/.gemini/antigravity/mcp_config.json`) + `protocols: [stdio]` drops remote HTTP servers | Passes `${VAR}` strings or plaintext from `~/.claude.json` | Good on Codex (`# BEGIN/END AGENTSYNC` markers); overwrites Antigravity `mcp_config.json` | `agentsync status` (stale / out-of-sync check, exit code `2`) | Newly published (PyPI v0.1.0, 2026-12) |
| **`dallay/agentsync`** (`agentsync` crate v1.54.0 / `@dallay/agentsync`) | Rust (MIT) | Project `.agents/agentsync.toml` symlink (`symlink` & `symlink-contents`) + MCP merge | Instructions, Skills, MCP, Agents, Commands | **Project-only** (explicitly excludes global user configs) | Writes Antigravity workspace MCP; legacy `.agent/` rules/skills; no global Antigravity MCP | Plaintext `env` in project `agentsync.toml` + whole-file backups | Strong: `symlink-contents` + MCP journal preserves unmanaged servers | `status --json` + `doctor` | Active Rust CLI (91 stars, v1.54.0, 2026-12) |
| **`Dudude-bit/mcp-sync`** (`mcp-sync` crate v1.0.0) | Rust (MIT) | `mcp.yaml` generator + file watcher + `cdylib` plugins | MCP only | Global + Project | **Incorrect** (writes VS Code `{ "servers": ... }` to `~/Library/Application Support/Antigravity/User/mcp.json`) | `${VAR}` env expansion into target JSON | Backup file before full target serialization | `mcp-sync diff` + `validate` + `watch` | Abandoned / upstream GitHub repo removed (crate v1.0.0, 2026-01) |
| **`EnjoyableWork/mcp-sync`** (`enjoyable-mcp-sync` crate) | Rust (MIT) | Transactional reconciler across global clients | MCP only (**STDIO only**) | Global user configs | None (supports Codex, Cursor, VS Code, Windsurf, Cline, Claude Desktop; not Antigravity or `~/.claude.json`) | Literal `env` values in `config.toml`; redacted in `list` / `--dry-run` | Excellent: `flock`, comment-preserving TOML/JSONC AST edits, rollback on error | `--dry-run` plan + `mcp-sync test <server>` stdio handshake | Active niche tool (2026-10) |
| **`dhvcc/code-agnostic`** | Python (GPL-3.0) | Hub (`~/.config/code-agnostic/`) compiler (`plan` / `apply` / `import`) | MCP, Rules, Skills, Agents | Global + Workspace + Project | **None** (Claude, Codex, Cursor, OpenCode only) | `${VAR}` references (compiled to `${VAR}` / `{env:VAR}` / Codex `env_vars`; no Keychain/1Password) | Strong: `.sync-state.json` tracks managed entries and skips unmanaged files | `status`, `plan`, `explain-lossiness`, `restore` | Thoughtful architecture, small footprint (3 stars, GPL-3.0, 2026-08) |
| **`yiftahb/agsync`** (`agsync-cli` on npm) | TypeScript (MIT) | Repo `.agsync/` compiler + `agsync-lock.yaml` remote skill lockfile | Instructions, Commands, Skills, Subagents, MCP | **Project-only** (plus monorepo subdirectories) | Legacy `.agent/` rules/skills/workflows; **no Antigravity MCP support** | Loads `.env` and writes expanded values into generated MCP files | Tracks `managedFiles` in lockfile; merges `.mcp.json` | `--check` / `--frozen` CI drift mode | Early stage (11 stars, 2026-09) |
| **`dyoshikawa/rulesync`** (`rulesync` v50.0.0 on npm) | TypeScript + Bun single binary (MIT) | `.rulesync/` multi-target compiler across 60+ targets | Rules, Ignore, MCP, Commands, Subagents, Skills, Hooks | Project + Global (`--global`) | **Deep 2026 support** (`antigravity-ide`, `antigravity-cli`, `antigravity-plugin`: `~/.gemini/config/`, `serverUrl`, `timeoutSeconds`) | Raw strings / `${VAR}` pass-through only; no Keychain or wrapper | **Unsafe on Claude & AGY MCP:** `{ ...json, mcpServers }` wipes unmanaged servers in `~/.claude.json` and `mcp_config.json` (Codex has opt-in preservation); copies skills | `rulesync doctor` (frontmatter, size caps, stale checks; no live target diff) | Mature & widely used (1,739 stars, v50.0.0, 2026-12) |
| **`intellectronica/ruler`** (`@intellectronica/ruler` v0.3.46) | TypeScript (MIT) | `.ruler/` Markdown concatenator + MCP/skill distributor | Rules, MCP, Skills, Subagents | Project-centric (`~/.config/ruler` fallback source, writes to project) | Legacy `.agent/rules/ruler.md` & `.agent/skills/`; **no Antigravity MCP** (`supportsMcpStdio = false`) | Plaintext headers/env in `ruler.toml` | Backup `.bak` + `revert`; `merge` or `overwrite` MCP strategy | None (idempotent `apply` only) | Popular rule distributor (3,024 stars, v0.3.46, 2026-10) |
| **`vercel-labs/skills`** (`npx skills`) | TypeScript (MIT) | Package installer (`~/.agents/skills/` canonical copy + per-agent symlinks) | **Skills only** | Global + Project | Current (`antigravity` -> `~/.gemini/config/skills`, `antigravity-cli` -> `~/.agents/skills`) | N/A (skills only) | Per-skill folder install/remove; preserves sibling skills | `skills check` / `update` via v2 `skills-lock.json` tree hash | Ecosystem standard for skills (44.1k stars, 2026-12) |
| **`1MCP` (`1mcp-app/agent` v0.41.0)** | TypeScript (Apache-2.0) | Local HTTP/SSE aggregator daemon + stdio `proxy` + OAuth 2.0 + progressive CLI mode | MCP runtime gateway only | Local daemon / network | Indirect (point `mcp_config.json` at single `1mcp` endpoint) | Implements OAuth + `docker-credential-osxkeychain`; `${ENV}` in config | Replaces N harness entries with 1 gateway entry | Live daemon health & config hot-reload | Mature MCP gateway (549 stars, v0.41.0, 2026-12) |
| **`MetaMCP` (`metatool-ai/metamcp`)** | TypeScript + Postgres + Docker (MIT) | Containerized multi-tenant MCP aggregator, namespace & middleware UI | MCP runtime gateway only | Docker Compose stack | Indirect (via Streamable HTTP / SSE / `mcp-proxy`) | Stored inside PostgreSQL database | Replaces N harness entries with namespace endpoints | Web UI server status | Heavy team server (2,761 stars; **archived**) |
| **`mcp-proxy`** (`sparfenyuk` Python v0.15.2 / `punkpeye` TS v6.11.8) | Python / TypeScript (MIT) | Lightweight 1-to-1 stdio <-> HTTP/SSE transport bridge | MCP transport proxy | Per-server CLI process | Bridges SSE or header-injected HTTP servers into stdio clients | CLI flags / env vars passed by parent process | N/A (building block) | N/A | Standard transport shim (2,862 / 300 stars, 2026) |

---

## 2. Per-Project Source Audit Notes (Verified Facts)

### 2.1 `lidge-jun/agent-sync` (`@bitkyc08/agent-sync` v0.1.9)
- **What we inspected:** `src/core/skill-sync.ts`, `src/core/mcp-sync.ts`, `src/core/mcp-converter.ts`, `src/targets/*.ts`.
- **Good ideas:**
  - `isSameRealDir()` in `src/core/skill-sync.ts` checks filesystem `(dev, ino)` equality via `fs.stat` and explicitly catches `ELOOP` before creating or replacing skill symlinks, preventing self-referential symlink loops.
- **Defects & limitations:**
  - `src/targets/claude.ts` writes global MCP servers to `~/.mcp.json` instead of `~/.claude.json` (`mcpServers`), so Claude Code ignores its global MCP output.
  - `src/core/mcp-converter.ts` assumes every MCP server has `command` and `args` (STDIO-only); remote HTTP servers (such as OAuth or header-authenticated SaaS endpoints) fail conversion.
  - `src/targets/codex.ts` strips `[mcp_servers.*]` blocks from `~/.codex/config.toml` with a regular expression and overwrites unmanaged entries.
  - Skills sync only runs inside a project directory (`.agent/skills` linked to `.agents/skills` and `.claude/skills`); there is no global `~/.claude/skills` / `~/.agents/skills` / `~/.gemini/config/skills` reconciliation.

### 2.2 `agent-rules-sync` (`dhruv-anand-aintech/agent-rules-sync`, PyPI v1.5.3)
- **What we inspected:** `agent_rules_sync/daemon.py`, `mcp_sync.py`, `skills_sync.py`, `settings_sync.py`, `agent_antigravity_cli.py`, `agent_claude.py`, `agent_codex.py`.
- **Good ideas:**
  - `daemon.py` supports heading-scoped rule filtering (`## Claude Code Specific`, `## Codex Specific`), allowing one shared Markdown document to carry harness-targeted subsections that are stripped for other targets.
  - `settings_sync.py` strips machine-specific keys before syncing settings across machines and writes timestamped backups under `~/.config/agent-rules-sync/.backups/`.
- **Defects & limitations:**
  - **Bidirectional newest-`mtime` copy hazard:** When any watched file changes, `daemon.py` propagates the newest file after a 3-second debounce to every other harness. An accidental truncation or malformed edit in one harness overwrites all other harnesses within 3 seconds.
  - **Invalid Antigravity path:** `agent_antigravity_cli.py:12` writes an Antigravity plugin to `~/.gemini/antigravity-cli/plugins/agent-rules-sync-mcp/`, a directory that neither Antigravity App (`~/.gemini/config/plugins/`) nor `agy` CLI discovers.
  - `mcp_sync.py` omits Codex (`~/.codex/config.toml`) from MCP synchronization altogether and copies skill directories instead of symlinking them.

### 2.3 `agentsync-cli` (`spyrae/agentsync`, PyPI v0.1.0)
- **What we inspected:** `src/agentsync/cli.py`, `core.py`, `parsers/mcp.py`, `generators/codex.py`, `generators/antigravity.py`, `config.py`.
- **Good ideas:**
  - `generators/codex.py` uses explicit `# BEGIN AGENTSYNC MCP` / `# END AGENTSYNC MCP` delimiters inside `~/.codex/config.toml` so non-MCP settings outside the fenced block remain untouched.
  - `parsers/mcp.py` flags case-insensitive duplicate server IDs (`Figma` vs `figma`) and supports `exclude_servers` and `exclude_sections`.
  - Clean CLI automation contract: exit code `0` in sync, `1` validation error, `2` drift detected in `agentsync status`.
- **Defects & limitations:**
  - Hardcodes Claude Code (`~/.claude.json`, `.mcp.json`, `CLAUDE.md`) as the sole source of truth, making it impossible to author Codex-only servers (such as built-in `node_repl` or long-timeout local analyzers) or per-harness transport overrides.
  - Does **not** manage skills at all.
  - `config.py` defaults Antigravity to `protocols = ["stdio"]` and legacy `~/.gemini/antigravity/mcp_config.json`, silently dropping remote HTTP MCP servers.

### 2.4 `dallay/agentsync` (Rust `agentsync` v1.54.0)
- **What we inspected:** `src/linker.rs`, `src/mcp.rs`, `src/config.rs`, `src/commands/doctor.rs`, `src/commands/status.rs`, `src/skills/`.
- **Good ideas:**
  - **`symlink-contents` strategy (`src/linker.rs`):** Instead of symlinking the entire `.claude/skills` directory (which destroys any harness-local or plugin-dropped skills), it keeps the target `skills/` directory real and creates managed symlinks for individual entries inside it.
  - **Managed-key MCP journal (`src/mcp.rs`):** Records which server keys were written by `agentsync` so subsequent runs update or prune previously managed keys while preserving hand-authored servers in the same JSON/TOML file.
  - Recognizes native `.agents/skills/` readers to avoid redundant work in project scope.
- **Defects & limitations:**
  - Strictly **project-scoped** (`.agents/agentsync.toml` inside a repo); while it does write Antigravity workspace MCP configs, it explicitly excludes global user configurations (`~/.claude.json`, `~/.codex/config.toml`, `~/.gemini/config/mcp_config.json`, and user-level skill directories).
  - Project rules/skills mapping still uses legacy `.agent/` paths in several places.
  - Stores raw `env` values in `agentsync.toml` and persists full unredacted file copies in restore backups.

### 2.5 `Dudude-bit/mcp-sync` (`mcp-sync` crate v1.0.0) & `EnjoyableWork/mcp-sync` (`enjoyable-mcp-sync`)
- **What we inspected:**
  - `mcp-sync-1.0.0.crate` (`src/targets/antigravity.rs`, `src/targets/claude.rs`, `src/config.rs`, `src/sync.rs`).
  - `EnjoyableWork/mcp-sync` (`src/reconcile.rs`, `src/clients/*.rs`, `src/test_cmd.rs`, `src/lock.rs`).
- **Good ideas (from `EnjoyableWork/mcp-sync`):**
  - **Production-grade file mutation safety:** Exclusive advisory lockfile (`flock`) to serialize concurrent runs; AST-level comment-preserving edits for TOML and JSONC; secret redaction (`***`) in `list` and `--dry-run` diffs; transactional multi-client apply that rolls back already-written targets if a later target fails.
  - **Active health probe (`mcp-sync test <server>`):** Spawns the configured stdio MCP server and performs a bounded JSON-RPC `initialize` handshake check to verify the binary, arguments, and environment actually boot.
- **Defects & limitations:**
  - `Dudude-bit/mcp-sync` has a completely fabricated Antigravity target (`src/targets/antigravity.rs` writes VS Code's `{ "servers": ... }` schema to `~/Library/Application Support/Antigravity/User/mcp.json`, which Antigravity does not use), and its GitHub repository no longer exists.
  - `EnjoyableWork/mcp-sync` is MCP-only, **STDIO-only** (cannot represent Streamable HTTP or OAuth servers), lacks both Antigravity and Claude Code `~/.claude.json` adapters, and stores literal secrets in its source `config.toml`.

### 2.6 `dhvcc/code-agnostic`
- **What we inspected:** `code_agnostic/planner.py`, `applier.py`, `importer.py`, `lossiness.py`, `state.py`, `adapters/{claude,codex,cursor,opencode}.py`.
- **Good ideas:**
  - **Terraform-style lifecycle (`plan`, `apply`, `status`, `restore`)** backed by `.sync-state.json` ownership tracking, ensuring unmanaged files and unmanaged MCP server entries are never deleted.
  - **Interactive `import plan` / `import apply -i`** workflow for bootstrapping the hub from an existing setup.
  - **`explain-lossiness` command:** Explicitly tells the user when a canonical field (for example, a path-scoped rule or subagent tool restriction) has no exact representation in a target harness.
  - Opt-in `.git/info/exclude` management so project-level generated artifacts stay untracked without polluting a repository's shared `.gitignore`.
- **Defects & limitations:**
  - **Zero Antigravity support.**
  - Invents a proprietary skill bundle format (`meta.yaml` + `prompt.md`) compiled into copies rather than keeping native `SKILL.md` folders and symlinking them, breaking live skill edits and sibling `scripts/`/`references/` ergonomics.
  - Relies exclusively on `${VAR}` environment pass-through (no macOS Keychain, 1Password CLI, or launch wrapper), which fails in Antigravity `mcp_config.json` and macOS GUI launches where `.zshrc` variables are absent.
  - Licensed under GPL-3.0 and requires a Python runtime.

### 2.7 `yiftahb/agsync` (`agsync-cli`)
- **What we inspected:** `src/config/schema.ts`, `src/lockfile.ts`, `src/targets/{claude,codex,antigravity}.ts`, `src/mcp/`.
- **Good ideas:**
  - **`agsync-lock.yaml` with `--frozen` verification:** Pins remote Git-sourced skills by commit SHA and content digest.
  - **MCP `namespaces` and skill-to-MCP dependency warnings:** Tags MCP servers (e.g., `mobile`, `design`, `docs`), filters targets by namespace, and warns during sync if an enabled skill declares a dependency on an MCP server excluded for that target.
- **Defects & limitations:**
  - Project-only tool; uses obsolete Codex paths (`.codex/instructions.md`, `.codex/commands/`) and legacy Antigravity `.agent/` paths with no Antigravity MCP support; expands `.env` secrets directly into generated JSON files on disk.

### 2.8 `dyoshikawa/rulesync` (`rulesync` v50.0.0)
- **What we inspected:** `src/features/mcp/antigravity-mcp.ts`, `claudecode-mcp.ts`, `codexcli-mcp.ts`, `src/features/rules/antigravity-rule.ts`, `src/features/skills/`, `src/cli/commands/doctor.ts`.
- **Good ideas:**
  - **Accurate Antigravity 2026 schema translations (`antigravity-mcp.ts`, `antigravity-rule.ts`):**
    - Distinguishes `antigravity-ide` / App (`~/.gemini/config/`), `antigravity-cli`, and `antigravity-plugin`.
    - Maps `url` <-> `serverUrl` and `timeout` (ms) <-> `timeoutSeconds` (seconds).
    - Explicitly deletes `"type"` and empty `"args"` / `"env"` on remote `serverUrl` entries so `agy` validation succeeds (`agy 1.5.32` ignores `"type"` and fails on empty `"args"` / `"env"`).
    - Splits global Antigravity rules into `~/.gemini/config/rules/*.md` with valid `trigger:` frontmatter to stay under Antigravity's 24,000-byte per-file ceiling.
  - **`rulesync doctor` (`doctor.ts`):** Validates frontmatter fields with Levenshtein typo suggestions and checks byte/character budgets before sync.
- **Defects & limitations:**
  - **Destructive MCP clobber bug on Claude & Antigravity (verified in source):** While `rulesync` offers an opt-in option to preserve unmanaged Codex servers, both `claudecode-mcp.ts:167` (`{ ...existingJson, mcpServers: generatedServers }`) and `antigravity-mcp.ts:265` replace the entire `mcpServers` dictionary instead of merging only managed server keys. Any hand-made or Harness-UI-added MCP server in Claude or Antigravity is silently wiped on `rulesync generate --global`.
  - Generates **copies** of skill folders instead of symlinks, so editing a skill inside `~/.claude/skills/` or `~/.agents/skills/` immediately re-introduces drift.
  - `rulesync import` only imports **one** target at a time with no 3-way deduplication, conflict diffing, or cross-harness server grouping.
  - No macOS Keychain, 1Password, or dynamic `headersHelper` / stdio wrapper secret injection.

### 2.9 `intellectronica/ruler` (`@intellectronica/ruler` v0.3.46) & `vercel-labs/skills` (`npx skills`)
- **`ruler` (`src/agents/AntigravityAgent.ts`, `ClaudeAgent.ts`, `CodexCliAgent.ts`):**
  - *Worth taking:* `<!-- Source: <relpath> -->` provenance headers in concatenated instructions and clean `ruler revert` backed by `.bak` snapshots.
  - *Gaps:* Project-centric (`apply` targets a repository working tree rather than reconciling global `~/.claude.json`, `~/.codex/config.toml`, and `~/.gemini/config/mcp_config.json`), legacy `.agent/` Antigravity paths with `supportsMcpStdio = false`, no `doctor`/`status`, plaintext secrets in `ruler.toml`.
- **`vercel-labs/skills` (`src/agents.ts`, `src/lock.ts`, `docs/agents.md`):**
  - *Worth taking:* Canonical symlink topology (`~/.agents/skills/<name>` symlinked to per-agent dirs; `docs/agents.md` confirms `~/.gemini/config/skills` for Antigravity and `~/.agents/skills` for Codex + `antigravity-cli`) and its **deterministic v2 directory tree SHA-256 hash** (LF-normalized relative paths + sizes + bytes) for drift detection.
  - *Gaps:* Skills installer only; does not manage MCP servers, instructions, rules, secrets, or harness overrides.

### 2.10 MCP Gateways & Transport Bridges (`1MCP`, `MetaMCP`, `mcp-proxy`)
- **`1MCP` (`1mcp-app/agent` v0.41.0):**
  - Runs a persistent local Node HTTP/SSE aggregator daemon (`1mcp serve`) or stdio proxy (`1mcp proxy`), implements OAuth 2.0 (storing gateway OAuth tokens via `docker-credential-osxkeychain`), and provides a progressive-disclosure CLI (`instructions -> inspect -> run`).
- **`MetaMCP` (`metatool-ai/metamcp`, archived):**
  - Archived multi-container Docker + PostgreSQL web server grouping downstream MCP servers into middleware-enabled endpoints.
- **`mcp-proxy` (`sparfenyuk/mcp-proxy` & `punkpeye/mcp-proxy`):**
  - Stateless per-process bridges translating stdio <-> Streamable HTTP or legacy SSE.
- **Assessment for `agent-hub` (`[Inference]`):**
  - Making a central daemon gateway (`1MCP` or archived `MetaMCP`) the primary MCP mechanism on a single developer workstation introduces a background daemon single point of failure, hides per-server identity from each harness's native `/mcp` status UI, flattens per-server tool approval policies (Codex `[mcp_servers.<id>.tools.<tool>]`, Claude `mcp__<server>__<tool>` permissions, Antigravity `tools.<tool>.eager` and sidecars), and interposes a gateway into native harness OAuth flows. Moreover, all three harnesses already implement native lazy tool loading in 2026, eliminating the original token-bloat rationale for local gateways.
  - Conversely, a **stateless per-server stdio bridge** (modeled on `mcp-proxy` or built directly into `agent-hub bridge-http <server>`) is the cleanest surgical fix for the two gaps Antigravity cannot handle natively: legacy SSE servers and zero-secret-on-disk dynamic HTTP auth headers.

---

## 3. Consolidated "Ideas Worth Taking" vs. "Gaps `agent-hub` Will Fix"

### Ideas Worth Taking into `agent-hub`
1. **Per-skill `symlink-contents` + `(dev, ino)` loop guard** (`dallay/agentsync` + `lidge-jun/agent-sync` + `vercel-labs/skills`): Keep target `skills/` folders as real directories, link individual managed skills into them, verify inode/loop safety before linking, and compute deterministic directory tree SHA-256 hashes.
2. **Managed-key ownership ledger + comment-preserving TOML AST edits + `flock` + transactional rollback** (`EnjoyableWork/mcp-sync` + `dhvcc/code-agnostic`): Mutate only the server keys listed in the local state manifest using comment-preserving TOML (`toml_edit`) and strict JSON patchers under an exclusive file lock, preserving all hand-authored entries and rolling back on write errors.
3. **Antigravity 2026 field sanitizer & rule budget checks** (`dyoshikawa/rulesync`): Target `~/.gemini/config/` directly (preserving `~/.gemini/antigravity/*` symlinks), emit strict RFC 8259 JSON, convert `url` -> `serverUrl` and `timeout` -> `timeoutSeconds`, strip `"type"` and empty `"args"`/`"env"` on remote HTTP entries, and enforce 24 KB rule/skill caps in `doctor`.
4. **Bounded JSON-RPC `initialize` probe & lossiness diagnostics** (`EnjoyableWork/mcp-sync` + `dhvcc/code-agnostic` + `yiftahb/agsync`): Let `agent-hub doctor --probe` test-boot stdio/HTTP servers with redacted diagnostics, report capability lossiness per harness, and warn when an enabled skill depends on an MCP server disabled for that target.
5. **Clean automation exit codes & fenced managed blocks** (`agentsync-cli` + `intellectronica/ruler`): Exit `0` (clean), `1` (config/runtime error), `2` (drift detected) for CI and IDE automation hooks, and use `<!-- agent-hub:begin -->` / `<!-- agent-hub:end -->` markers inside `CLAUDE.md`, `AGENTS.md`, and `GEMINI.md`.

### Critical Gaps Across All Reference Tools That `agent-hub` Fixes
1. **Zero tools safely merge global MCP servers across Claude (`~/.claude.json`), Codex (`~/.codex/config.toml`), and Antigravity (`~/.gemini/config/mcp_config.json`) without clobbering unmanaged servers or dropping HTTP/OAuth servers.** (`rulesync` wipes unmanaged `mcpServers` on Claude and Antigravity; `EnjoyableWork/mcp-sync` lacks HTTP, Claude Code CLI, and Antigravity; `dallay/agentsync` and `agsync` are project-only.)
2. **Zero tools integrate cross-platform OS credential stores with launch-time stdio (`run-mcp`) and HTTP (`headersHelper` / `http_headers_helper`) secret injection.** Every existing tool either writes plaintext secrets into target files or relies on `${VAR}` strings that fail in Antigravity and GUI app launches.
3. **Zero tools perform a 3-way multi-harness `adopt` / `import`** that unifies a drifted workstation (cross-directory symlinks, 12 dangling symlinks, 18 duplicate folder copies, 9 drifted `SKILL.md` files, app-managed entries like Codex `node_repl`, and per-harness transport differences).
4. **Zero tools inspect active Claude, Codex, and Antigravity plugins by endpoint** to prevent duplicate MCP registrations when a server is already supplied by a native harness plugin.
