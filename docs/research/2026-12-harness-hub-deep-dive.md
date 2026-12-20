> Historical research. See the [AgentHub v0.1 plan](../plan/) for the final architecture and local `0600` secret store decisions.

# `agent-hub`: Research & Architecture Deep Dive for Cross-Harness Skills, MCP & Instructions Management

**Date:** 2026-12-18
**Target Harnesses (macOS first):** Claude Code (`2.1.348`), OpenAI Codex (`codex-cli 0.178.0` + Desktop App + IDE Extension), Google Antigravity (`agy 1.5.32`, Desktop App `2.42.0`, Standalone IDE `2.10.0`)
**Status:** Research & Initial Architecture Study (See `docs/plan/` for the revised v0.1 cross-platform product & architecture plan)
**Companion References:**
- [per-harness-schemas.md](./per-harness-schemas.md): Exhaustive file paths, frontmatter matrices, JSON/TOML schemas, and anonymized on-disk audit tables.
- [reference-projects-matrix.md](./reference-projects-matrix.md): File- and line-level source audit notes across 14 open-source sync tools, bridges, and MCP gateways.

> **Post-Audit Revision & Anonymization Note (2026-12-18):** Workstation-specific server, plugin, and external folder names in this initial study have been anonymized to neutral open-source developer placeholders (`issue-tracker`, `code-index`, `mobile-profiler`, `design-system-mcp`, `binary-analyzer`, `workspace-ops`, `gui-driver`, `doc-generator`, `~/.local/share/dev-kit/skills`) prior to open-source publication. All factual corrections from independent review are applied in-place below (`agy 1.5.32` strict RFC 8259 JSON, `type` ignored by Codex/Antigravity, `disable-slash-command`, 9 drifted skills, 18 duplicate copies, 12 dangling symlinks, `MetaMCP` archived, `1MCP` OAuth support, `dallay/agentsync` workspace MCP, and `rulesync` Codex opt-in preservation). For the finalized cross-platform v0.1 scope and security architecture, read `docs/plan/product-plan.md` and `docs/plan/architecture.md`.

---

## Executive Summary

Maintaining Claude Code, Codex, and Antigravity separately on one developer workstation duplicates configurations across at least five global skill directories, three incompatible MCP configuration schemas (two strict JSON dialects and TOML), and three global instruction files (`CLAUDE.md`, `AGENTS.md`, `GEMINI.md`). A read-only structural audit found **191 visible skill entries resolving to 124 unique skills**, including **9 skills whose `SKILL.md` contents have already drifted**, **18 duplicated folder copies**, **12 dangling symlinks** in `~/.claude/skills` alongside cross-pointing symlinks between `~/.claude/skills` and `~/.agents/skills`, **12 skills** in the CLI-only `~/.gemini/skills` root (visible in the Desktop App only because duplicate copies also existed in `~/.gemini/config/skills`), and **10 logical MCP servers** duplicated or inconsistently named across `~/.claude.json`, `~/.codex/config.toml`, and `~/.gemini/config/mcp_config.json`.

We audited 14 open-source tools, bridges, and MCP gateways from source. None solves this cleanly: the broadest generator (`rulesync` v50.0.0) overwrites the entire `mcpServers` map on Claude Code and Antigravity (though it has an opt-in to keep unmanaged Codex servers), copies skills instead of symlinking them, and lacks secret-store integration; Rust MCP reconcilers (`EnjoyableWork/mcp-sync`, `Dudude-bit/mcp-sync`) either omit Streamable HTTP and Antigravity or write to a non-existent VS Code path; project-scoped tools (`dallay/agentsync`, `agsync`, `ruler`) ignore global user configs; and full MCP aggregator daemons (`1MCP` with OAuth, and archived `MetaMCP`) introduce a runtime single point of failure while flattening per-server tool permissions and native 2026 lazy tool loading.

We design **`agent-hub`**, a single-binary **Rust** tool:
- **Skills** live once as canonical directories in the hub config directory (plus mounted external tool roots like `~/.local/share/gui-driver/skills`) and are linked per skill (`symlink-contents`) into `~/.claude/skills/`, `~/.agents/skills/`, and `~/.gemini/config/skills/`, preserving unmanaged sibling skills and live-reload editing.
- **MCP servers** live once as logical definitions in `mcp.toml` with per-harness exclusions and overrides, compiled via key-scoped merges into `~/.claude.json`, `~/.codex/config.toml`, and `~/.gemini/config/mcp_config.json` without touching unmanaged keys or breaking Antigravity's `~/.gemini/config/` migration symlinks.
- **Secrets** never appear in git-trackable hub files; `mcp.toml` stores typed URI references (`keychain://`, `env://`) injected at launch time via `agent-hub run-mcp <id>` (stdio) and `agent-hub mcp-headers <id>` (Claude/Codex `headersHelper`).
- **Instructions** compile into fenced `<!-- agent-hub:begin -->` / `<!-- agent-hub:end -->` blocks inside `~/.claude/CLAUDE.md`, `~/.codex/AGENTS.md`, and `~/.gemini/GEMINI.md` (scheduled for v0.2), leaving personal notes outside the fence untouched.
- **Native plugins and hooks** remain per-harness, while `agent-hub` reads active plugin manifests by endpoint to prevent duplicate MCP registrations (such as `mobile-profiler` supplied by a native plugin).

### Epistemic Discipline: Verified Facts vs. Inferences

Throughout this report:
- **[Verified Fact]** denotes behavior confirmed directly in official vendor documentation fetched on 2026-12-18, upstream open-source source code inspected during this study, or read-only structural metadata on this Mac.
- **[Inference / Design]** denotes architectural deductions, trade-off evaluations, and design choices proposed for `agent-hub`.

---

## 1. Per-Harness Configuration Surface & Current Machine Audit

Full schema tables appear in [per-harness-schemas.md](./per-harness-schemas.md). Below are the verified facts and operational asymmetries that directly shape `agent-hub`.

### 1.1 Versions & Official Documentation Audited (`[Verified Fact]`)

- **Claude Code:** Installed CLI `2.1.348 (Claude Code)`. Official docs: `https://code.claude.com/docs/en/{claude-directory,skills,mcp,memory,settings,hooks-guide,sub-agents,debug-your-config}.md` and `plugins/{overview,components}.md`.
- **OpenAI Codex:** Installed CLI `codex-cli 0.178.0` (shares `~/.codex/` and `~/.agents/` with Codex Desktop App and IDE extension). Official docs indexed at `https://developers.openai.com/codex/llms.txt` (`https://learn.chatgpt.com/docs/{build-skills,skills-and-plugins,hooks,plugins,build-plugins}.md`, `extend/mcp.md`, `config-file/{config-basic,config-reference}.md`, `agent-configuration/{agents-md,rules,subagents}.md`).
- **Google Antigravity:** Installed CLI `agy 1.5.32`; public `https://antigravity.google/api/releases.json` lists Desktop App `2.42.0` (2026-12-17), CLI `1.5.30` (`1.5.32` local), Standalone IDE `2.10.0` (2026-12-04). Official docs: `https://antigravity.google/docs/{skills,mcp,rules,hooks,plugins,build-plugins,customization-discovery,subagents}.md`, `cli/reference.md`, `migration/{claude-code,codex}.md`.

### 1.2 Side-by-Side Surface Summary (`[Verified Fact]`)

| Capability | Claude Code (`2.1.348`) | OpenAI Codex (`0.178.0` + Desktop) | Google Antigravity (`agy 1.5.32` / App `2.42.0` / IDE `2.10.0`) |
| :--- | :--- | :--- | :--- |
| **Global Skills** | `~/.claude/skills/<name>/SKILL.md` (does **not** scan `~/.agents/skills/`). | `~/.agents/skills/<name>/SKILL.md` + legacy `~/.codex/skills/<name>/SKILL.md`. | `~/.gemini/config/skills/` (all surfaces; wins over `~/.agents/skills/`), `~/.agents/skills/` (App + CLI `1.5.16+`), plus **CLI-only** `~/.gemini/skills/` and `~/.gemini/antigravity-cli/skills/`. |
| **Project Skills** | `.claude/skills/<name>/SKILL.md` (walks up to repo root; child `.claude/skills/` lazy on file read). | `.agents/skills/<name>/SKILL.md` (walks up from CWD to repo root). | `.agents/skills/<name>/SKILL.md` (walks up to `.git`/`.jj` root; 1-level scan unless SemVer or `skills.json`). |
| **Symlink Support** | Official; deduplicates circular/shared targets by real path (`skills.md`). | Official (`build-skills.md`); **does not deduplicate** same skill name across two scanned roots! | `~/.gemini/antigravity/skills` symlinks to `~/.gemini/config/skills`; per-skill global loader symlink behavior marked for 3-surface spike verification. |
| **Skill Frontmatter Quirks** | Optional `name`/`description` (1,536-char combined description cap); `disable-model-invocation: true` disables auto-trigger; `user-invocable: false` hides from `/`. | Requires `name` & `description`; **`0.176.0+` omits descriptions from initial CLI prompt by default** (`omit_skill_descriptions = true`); auto-trigger controlled in `agents/openai.yaml` (`policy.allow_implicit_invocation`). | Requires `description`; `disable-slash-command: true` hides `/` command while keeping autonomous model use; preloads up to **24,000 bytes**; shares **20,000-token** customization budget. |
| **Global MCP File** | `~/.claude.json` -> `"mcpServers"` (JSON; shares file with 74 app-state keys & 29 `projects` entries). | `~/.codex/config.toml` -> `[mcp_servers.<id>]` (TOML; plus optional `<profile>.config.toml`). | `~/.gemini/config/mcp_config.json` -> `"mcpServers"` (**strict RFC 8259 JSON**; `agy 1.5.32` rejects `//` comments; `~/.gemini/antigravity/mcp_config.json` symlinks here). |
| **Project MCP File** | `<repo>/.mcp.json` (shared) + `~/.claude.json` `projects[path].mcpServers` (local). | `<repo>/.codex/config.toml` (trusted projects only). | `<workspace>/.agents/mcp_config.json` (workspace-trust gated). |
| **MCP Transport Rules** | `stdio`, `http` (**`"type": "http"` mandatory** on `url` entries or skipped as stdio!), `sse` (deprecated), `ws`. | `stdio` (`command`) & Streamable HTTP (`url`); inferred, ignores `type` key. | `stdio` (`command`) & Streamable HTTP (`serverUrl` or `url`). **Legacy SSE unsupported.** **Ignores `"type"`, fails on empty `"args"`/`"env"` on remote entries.** |
| **Env / Dynamic Secrets** | `${VAR}` & `${VAR:-default}` everywhere; `"headersHelper"` shell command (refreshes on `401`/`403`). | No `${VAR}` in strings; uses `env_vars = [...]`, `bearer_token_env_var`, `env_http_headers`, `http_headers_helper`, `http_headers_helper_env_vars`. | **No OS `${VAR}` interpolation** and **no `headersHelper`** in standalone `mcp_config.json`. |
| **OAuth Handling** | `/mcp` or `claude mcp login`; tokens in macOS Keychain. | `codex mcp login` (CIMD + DCR); `mcp_oauth_credentials_store` (`auto\|file\|keyring`). | `/mcp` Authenticate (CIMD + DCR) or `google_credentials`; tokens in `~/.gemini/antigravity/mcp_oauth_tokens.json`. |
| **Instructions & Rules** | `~/.claude/CLAUDE.md`, `./CLAUDE.md`, `rules/**/*.md` (`paths:` globs; `@path` imports). Reads `AGENTS.md` only if no `CLAUDE.md` exists (`v2.1.277+`). | `~/.codex/AGENTS.md` (`AGENTS.override.md`), repo `AGENTS.md` (32 KiB cap). `~/.codex/rules/*.rules` are **Starlark sandbox policies**, not prompt prose! | `~/.gemini/GEMINI.md` (`AGENTS.md`), `~/.gemini/config/rules/*.md`, `.agents/rules/*.md` (**mandatory `trigger:` frontmatter** or silently dropped; 24 KB/file & 20k-token caps; `@[label](path)` inline syntax). |
| **Live Reload vs Restart** | **Live:** skills, subagents, `settings.json` hooks. **Restart / `/mcp`:** `~/.claude.json` & `.mcp.json` MCPs, root `CLAUDE.md`. | **Live:** skill edits (`SKILL.md`). **Restart required:** `config.toml` (MCPs, `[skills.config]`), `AGENTS.md`, `.rules`, `hooks.json`, `agents/*.toml`. | **Live (every turn):** skills (`/skills reload` for CLI menu), rules, `hooks.json`. **Per-server Restart in `/mcp`:** `mcp_config.json` command/env changes. |

### 1.3 Eight High-Impact Findings from Disk + Docs (`[Verified Fact]`)

1. **Antigravity `~/.gemini/config/` migration symlink trap:** On this machine, `~/.gemini/config/.migrated` exists, and both `~/.gemini/antigravity/mcp_config.json` and `~/.gemini/antigravity/skills` are symlinks into `~/.gemini/config/`. Any tool that atomically `rename()`s a temp file onto `~/.gemini/antigravity/mcp_config.json` destroys the symlink and causes `~/.gemini/config/` and `~/.gemini/antigravity/` to diverge. `agent-hub` must resolve `realpath()` and write directly to `~/.gemini/config/mcp_config.json`.
2. **Antigravity CLI-only vs. App/IDE skill roots:** `~/.gemini/skills/` held 12 skills on the audited workstation. Per `https://antigravity.google/docs/skills.md`, `~/.gemini/skills/` and `~/.gemini/antigravity-cli/skills/` are loaded **only by `agy` CLI** (bypassing `skills.json` exclusions) and are **invisible to Antigravity Desktop App and standalone IDE** (on the audited workstation those 12 skills also had copies in `~/.gemini/config/skills`, which is why the App still saw them). `~/.gemini/config/skills/` is read by all three Antigravity surfaces (App, CLI, and standalone IDE).
3. **Codex multi-root skill scanning (`~/.agents/skills` and `~/.codex/skills`):** Codex scans both `~/.agents/skills` (44 entries on the audited workstation) and legacy `~/.codex/skills` (41 plain directory copies) and does not deduplicate matching skill names across roots (`build-skills.md`). On the audited workstation the two folders had zero overlapping names, so double-listing had not yet triggered, but writing a shared skill into `~/.agents/skills` without checking `~/.codex/skills` would immediately duplicate it.
4. **Dangling symlinks, cross-pointing links & active content drift:** `~/.claude/skills` (52 entries) contained **12 dangling symlinks** pointing to deleted targets alongside cross-pointing symlinks into `~/.agents/skills` and external tool directories (`~/.local/share/dev-kit/skills` and `~/.local/share/gui-driver/skills`), while `~/.agents/skills` linked 11 different skills back into `~/.claude/skills` (no circular symlink loop existed). Across 124 unique skills on disk, **9 shared skills already had different `SKILL.md` SHA-256 hashes** across harnesses, and **18 more were unlinked duplicate copies**.
5. **Codex `0.176.0+` omits skill descriptions by default:** Unless `[features] omit_skill_descriptions = false` is set in `~/.codex/config.toml`, Codex CLI sends only skill names and file paths in the initial prompt (`skills-and-plugins.md`), making descriptive hyphenated skill names essential (and making `omit_skill_descriptions = false` worth flagging in `agent-hub doctor`).
6. **Three incompatible MCP remote-server & timeout contracts:**
   - Claude requires `"type": "http"` alongside `"url"` (omitting `"type"` causes Claude to parse the entry as `stdio` and skip it) and expresses `"timeout"` in **milliseconds**.
   - Codex ignores `"type"`, distinguishes `http_headers` / `env_http_headers` / `http_headers_helper` / `http_headers_helper_env_vars` / `bearer_token_env_var`, and uses `startup_timeout_sec` and `tool_timeout_sec` in **seconds**.
   - Antigravity requires **strict JSON** (no `//` comments in `agy 1.5.32`), uses `"serverUrl"` + `"headers"` + `"timeoutSeconds"` in **seconds**, ignores `"type"`, **fails validation on empty `"args"`/`"env"`** on remote entries, **does not support legacy SSE**, and **performs zero OS `${ENV_VAR}` expansion** in `mcp_config.json` (while creating its own `.bak` copies on edits).
7. **Real-world MCP asymmetries (anonymized workstation archetypes):**
   - *Server naming + transport mismatch:* `issue-tracker-http` runs as native Streamable HTTP + OAuth in Claude and Codex, whereas Antigravity defines `issue-tracker-stdio` via an `npx` stdio wrapper.
   - *3-way plugin/transport split:* `mobile-profiler` is provided by a native Claude plugin (absent from `~/.claude.json` `mcpServers`), configured as a localhost HTTP URL in Codex, and configured as an `npx` stdio server in Antigravity.
   - *Duplicated secret headers:* `design-system-mcp` duplicates static authentication header values across all three files on disk (and Antigravity `.bak` copies).
   - *Harness-specific & app-managed servers:* `node_repl` (Codex app-managed built-in with 19 env keys, 4 `env_vars`, `startup_timeout_sec = 120`), `binary-analyzer` (`tool_timeout_sec = 450` + per-tool `[tools.*]` configs), and `workspace-ops` live only in Codex; `doc-generator` lives only in Claude; `context7` and `gui-driver` live in Claude and Codex but not Antigravity `mcp_config.json`.
8. **Shared state files cannot be whole-file templated:** `~/.claude.json` has 74 top-level app-state keys and 29 `projects` entries; `~/.codex/config.toml` has comments, model defaults, 12 `[plugins]`, 4 `[marketplaces]`, and 27 trusted `[projects]`. `agent-hub` must perform surgical key-scoped edits.

---

## 2. Reference Projects Analysis

We inspected the source code of 13 existing open-source tools and MCP gateways (detailed file/line notes in [reference-projects-matrix.md](./reference-projects-matrix.md)). All are treated strictly as design references.

### 2.1 Comparison Table (`[Verified Fact]`)

| Project | Approach | Scope & Coverage | Antigravity Support | Secret Handling | Merge / Non-Clobber Safety | Drift Detection | Maturity & Verdict |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **`lidge-jun/agent-sync`** (TS, v0.1.9) | Project skill symlinks + global MCP codegen | Project skills/docs; global MCP | Outdated (`~/.gemini/antigravity/`, `.agent/`; stdio-only) | Plaintext JSON | Clobbers `mcpServers`; regex-edits Codex TOML; writes wrong Claude path (`~/.mcp.json`) | None | Early prototype (4 stars) |
| **`agent-rules-sync`** (PyPI v1.5.3) | Background daemon: bidirectional newest-`mtime` copy | Global rules, skills, settings, MCP, shell history | Broken (`~/.gemini/antigravity-cli/plugins/` is undiscovered) | Plaintext copied across files | `.backups/` snapshots, but newest `mtime` overwrites whole files (omits Codex MCP) | Live `mtime` overwrite loop (no `status`) | Solo Python daemon |
| **`agentsync-cli`** (`spyrae`, PyPI v0.1.0) | One-way generator from **Claude Code** files | Global + project docs & MCP (**no skills**) | Outdated path + `protocols: [stdio]` drops HTTP MCPs | Plaintext / `${VAR}` from Claude | Fenced block in Codex TOML; overwrites Antigravity `mcp_config.json` | `status` command (exit code `2` on drift) | New release (v0.1.0) |
| **`dallay/agentsync`** (Rust v1.54.0) | Project `.agents/` symlinks + MCP merge | **Project-only** docs, skills, MCP, agents | Writes workspace MCP; legacy `.agent/` rules/skills; no global MCP | Plaintext `env` in project TOML | Strong: `symlink-contents` + MCP managed-key journal | `status --json` & `doctor` | Solid Rust CLI, wrong scope (no global configs) |
| **`Dudude-bit/mcp-sync`** (Rust crate v1.0.0) | `mcp.yaml` generator + watcher | Global + project MCP only | **Wrong** (writes VS Code `servers` JSON to `~/Library/Application Support/Antigravity/...`) | Expands `${VAR}` into target files | Full-file backup + overwrite | `diff`, `validate`, `watch` | Upstream GitHub repo deleted |
| **`EnjoyableWork/mcp-sync`** (Rust crate) | Transactional AST reconciler | Global **STDIO-only** MCP | None (no Antigravity, no `~/.claude.json`) | Literal values in source TOML; redacted CLI output | Best-in-class: `flock`, TOML/JSONC comment preservation, multi-file rollback | `--dry-run` plan + `test` JSON-RPC handshake | Strong MCP mechanics, missing HTTP/skills/targets |
| **`dhvcc/code-agnostic`** (Python, GPL-3.0) | `~/.config/code-agnostic/` compiler (`plan`/`apply`) | Global + workspace + project MCP, rules, skills, agents | **None** | `${VAR}` pass-through only (no Keychain/1Password/wrapper) | Strong `.sync-state.json` ownership ledger + `restore` | `status`, `plan`, `explain-lossiness` | Great lifecycle model; copies custom skill format, GPL-3.0 |
| **`yiftahb/agsync`** (`agsync-cli` npm) | Repo `.agsync/` compiler + Git skill lockfile | **Project-only** rules, skills, agents, MCP | Legacy `.agent/`; no Antigravity MCP | Expands `.env` plaintext into target files | Lockfile tracks `managedFiles` | `--check` / `--frozen` | Good lockfile/namespace ideas; outdated Codex/AGY schemas |
| **`dyoshikawa/rulesync`** (TS/Bun v50.0.0) | `.rulesync/` compiler across 60+ targets | Project + global rules, MCP, skills, agents, hooks | **Current 2026** (`~/.gemini/config/`, `serverUrl`, `timeoutSeconds`, 24 KB rule split) | Raw strings / `${VAR}` only | **Unsafe on Claude/AGY MCP:** `{ ...json, mcpServers }` wipes unmanaged servers (Codex has opt-in); copies skills | `doctor` (frontmatter/size checks; no live target diff) | Mature (1.7k stars), but clobbers Claude/AGY MCPs & copies skills |
| **`intellectronica/ruler`** (TS v0.3.46) | `.ruler/` rule concatenator + distributor | Project-centric rules, MCP, skills, agents | Legacy `.agent/`; **no Antigravity MCP** | Plaintext in `ruler.toml` | `.bak` + `revert`; optional JSON merge | None | Popular (3k stars), project-only orientation |
| **`vercel-labs/skills`** (`npx skills`) | Canonical `~/.agents/skills/` + symlinks | **Skills only** (global + project) | Current (`~/.gemini/config/skills` & `~/.agents/skills`) | N/A | Per-skill directory install/remove | v2 `skills-lock.json` tree SHA-256 | De facto skills installer (44k stars); skills-only |
| **`1MCP`** (`1mcp-app/agent` v0.41.0) | Local aggregator HTTP/SSE daemon + stdio proxy + OAuth | MCP runtime gateway only | Indirect (1 gateway URL/command) | Implements OAuth + `docker-credential-osxkeychain`; `${ENV}` | Replaces per-server entries with 1 gateway | Live daemon health | Adds daemon SPOF; flattens per-server permissions |
| **`MetaMCP`** (`metatool-ai/metamcp`) | Docker + Postgres multi-tenant MCP server | MCP runtime gateway only | Indirect | Stored in Postgres DB | Namespace endpoints | Web UI | Heavy Docker/Postgres stack; **archived** |
| **`mcp-proxy`** (`sparfenyuk` / `punkpeye`) | Stateless 1-to-1 stdio <-> HTTP/SSE bridge | Per-server transport shim | Bridges SSE or header-auth HTTP into stdio | Env / CLI args from parent | N/A (per-server process) | N/A | Ideal surgical pattern for SSE/header bridging |

### 2.2 Ideas Worth Taking (`[Inference / Design]`)

1. **`symlink-contents` per-skill linking + `(dev, ino)` cycle detection** (*from `dallay/agentsync`, `lidge-jun/agent-sync`, and `vercel-labs/skills`*): Keep `~/.claude/skills`, `~/.agents/skills`, and `~/.gemini/config/skills` as real directories, populate managed skills as per-skill symlinks inside them, check `(dev, ino)` before linking so self-links cannot occur, and hash skill trees deterministically (LF-normalized paths + byte lengths + contents).
2. **Ownership-tracked AST reconciliation with `flock` and rollback** (*from `EnjoyableWork/mcp-sync` and `dhvcc/code-agnostic`*): Track exact managed server keys, skill symlink paths, and instruction block digests in local state; edit `~/.codex/config.toml` via comment-preserving `toml_edit` and `~/.gemini/config/mcp_config.json` via strict RFC 8259 JSON patching under an exclusive file lock; redact secrets in diffs; roll back all targets if any write fails.
3. **Antigravity 2026 schema sanitizer & budget validator** (*from `dyoshikawa/rulesync`*): Target `~/.gemini/config/` directly while preserving `~/.gemini/antigravity/*` symlinks; strip `"type"` and empty `"args"`/`"env"` on remote `serverUrl` entries; convert `timeout` units cleanly; check Antigravity's 24 KB skill/rule limit in `doctor`.
4. **Terraform-style `plan`/`apply`, `explain-lossiness`, skill-to-MCP dependency warnings, and bounded `initialize` probing** (*from `code-agnostic`, `agsync`, and `EnjoyableWork/mcp-sync`*): Surface silent capability drops before writing files, warn if a skill requires an MCP server disabled for a target harness, and offer `agent-hub doctor --probe` to test-handshake configured MCP servers.
5. **Automation-ready status exit codes (`0` / `1` / `2`) and fenced Markdown blocks** (*from `agentsync-cli` and `ruler`*): Enable zero-friction CI/IDE checks and preserve user-written notes outside `<!-- agent-hub:begin -->` / `<!-- agent-hub:end -->`.

### 2.3 Critical Gaps `agent-hub` Will Fix (`[Inference / Design]`)

- **Non-destructive global MCP merging across all three 2026 schemas** (fixing `rulesync`'s Claude/Antigravity `mcpServers` wipe, `EnjoyableWork/mcp-sync`'s lack of HTTP/Antigravity/`~/.claude.json`, and `dallay/agentsync`'s project-only limit).
- **Zero-plaintext secrets in the hub** backed by OS credential stores and launch-time `run-mcp` / `mcp-headers` subcommands (solving GUI app `PATH`/env isolation and avoiding plaintext secret files).
- **Three-way `adopt` command** that cleans up dangling symlinks, mounts external tool skill directories without breaking their updaters, diffs drifted `SKILL.md` copies, skips app-managed entries (`node_repl`), and preserves per-harness targets.
- **Harness plugin awareness** so `agent-hub` detects MCP servers and skills already provided by enabled Claude, Codex, or Antigravity plugins by endpoint instead of double-registering them.

---

## 3. `agent-hub` Architecture & Design

```mermaid
flowchart LR
    subgraph Hub["~/.agent-hub/ (Git-Backed Source of Truth)"]
        H["hub.toml + mcp.toml"]
        SK["skills/<name>/SKILL.md"]
        IN["instructions/*.md"]
        ST[".state/manifest.json (gitignored)"]
    end

    subgraph Vault["Secret Providers (Never in Git)"]
        KC["macOS Keychain"]
        OP["1Password CLI (op://)"]
        EV["OS Env (env://)"]
    end

    subgraph Targets["Harness Targets on macOS"]
        CL["Claude Code\n~/.claude/skills/* (symlinks)\n~/.claude.json (mcpServers merge)\n~/.claude/CLAUDE.md (fenced block)"]
        CX["OpenAI Codex\n~/.agents/skills/* (symlinks)\n~/.codex/config.toml (toml_edit merge)\n~/.codex/AGENTS.md (fenced block)"]
        AG["Google Antigravity\n~/.gemini/config/skills/* + ~/.agents/skills/*\n~/.gemini/config/mcp_config.json (Strict JSON merge)\n~/.gemini/GEMINI.md (fenced block)"]
    end

    SK -->|per-skill symlinks| CL
    SK -->|per-skill symlinks| CX
    SK -->|per-skill symlinks| AG
    H -->|key-scoped merge| CL
    H -->|key-scoped merge| CX
    H -->|key-scoped merge| AG
    IN -->|managed block| CL
    IN -->|managed block| CX
    IN -->|managed block| AG
    KC -.->|launch-time exec / headersHelper| Targets
    OP -.->|launch-time exec / headersHelper| Targets
    EV -.->|launch-time exec / headersHelper| Targets
```

### 3.1 Source-of-Truth Layout & Git Strategy (`[Inference / Design]`)

`~/.agent-hub/` is designed to be a **private Git repository** (portable across Macs and auditable via `git log` / `git diff`), with machine-local state, backups, and any optional machine overrides excluded via `.gitignore`:

```text
~/.agent-hub/
├── .gitignore                 # Ignores .state/, hub.local.toml, *.bak
├── hub.toml                   # Enabled harnesses, external skill mounts, skill overrides, policies
├── hub.local.toml             # Optional gitignored machine-specific overrides (custom binary paths)
├── mcp.toml                   # Logical MCP server definitions, secret URIs, per-harness overrides
├── external.lock.toml         # Optional pinned Git refs & v2 tree SHA-256 hashes for third-party skills
├── instructions/
│   ├── shared.md              # Cross-harness engineering preferences injected into all 3 global files
│   ├── claude.md              # Optional appendix for ~/.claude/CLAUDE.md only
│   ├── codex.md               # Optional appendix for ~/.codex/AGENTS.md only
│   └── antigravity.md         # Optional appendix for ~/.gemini/GEMINI.md only
├── rules/                     # Optional modular rule files (compiled with frontmatter triggers where needed)
└── skills/
    └── <skill-name>/
        ├── SKILL.md           # Canonical Agent Skills definition (name + description required)
        ├── agents/
        │   └── openai.yaml    # Auto-maintained when policy/UI metadata or MCP deps are declared
        ├── references/
        ├── scripts/
        └── assets/
└── .state/                    # GITIGNORED local runtime state (0700 permissions)
    ├── lock                   # Advisory flock file serializing sync/adopt/watch writes
    ├── manifest.json          # Exact managed symlinks, MCP server keys, instruction block hashes
    └── backups/
        └── 20261218T193000Z/  # Pre-mutation 0600 file snapshots (auto-pruned to last N runs)
```

**Why TOML (`hub.toml` + `mcp.toml`) over YAML or JSON:**
- Supports inline `#` comments (unlike strict JSON) without YAML's indentation footguns or boolean coercion (`no`/`off`), aligns naturally with Codex's `config.toml` and Cargo/Rust tooling, and edits cleanly with `toml_edit`.

### 3.2 Sync Strategy Per Artifact & Non-Clobber Safety (`[Inference / Design]`)

| Artifact | Strategy | Why This Wins Over Alternatives | How Unmanaged Entries Stay Safe |
| :--- | :--- | :--- | :--- |
| **Skills** | **Per-skill directory symlinks (`symlink-contents`)** into `~/.claude/skills/<name>`, `~/.agents/skills/<name>`, and `~/.gemini/config/skills/<name>` (plus external mounts). | All 3 harnesses follow skill folder symlinks and live-reload `SKILL.md` edits. Generating copies (like `rulesync`) causes immediate drift whenever an agent or user edits a skill in place, and breaks relative `scripts/` paths. Linking into both `~/.agents/skills/` and `~/.gemini/config/skills/` gives Codex, Antigravity App, `agy` CLI, and Antigravity standalone IDE identical visibility without double-listing (Antigravity deduplicates `~/.gemini/config/skills/` over `~/.agents/skills/`). | Target parent directories remain real folders. `agent-hub` only updates or removes symlinks listed under `managed_skills` in `.state/manifest.json` whose `readlink()` still points to `~/.agent-hub/skills/*` or a declared external mount. Unmanaged skills (such as `.system` in `~/.codex/skills` or claude.ai's `synced/`) are never touched. |
| **MCP Servers** | **Key-scoped native config generation (AST / object merge)** into `~/.claude.json`, `~/.codex/config.toml`, and `~/.gemini/config/mcp_config.json`. | Symlinking MCP files is impossible because all 3 harnesses use incompatible schemas and embed `mcpServers` / `[mcp_servers]` inside larger files (`~/.claude.json`, `~/.codex/config.toml`). Using a central aggregator gateway (`1MCP` / archived `MetaMCP`) adds a daemon SPOF, interposes a gateway into native OAuth flows, flattens per-tool permissions (`binary-analyzer`, `workspace-ops`) and Antigravity `eager` hints, and duplicates native 2026 lazy tool loading. | Local state manifest tracks `managed_mcp_keys` per target file (plus the SHA-256 of each rendered server entry, excluding app-mutable subfields like `disabled`/`enabled`). On `sync`, `agent-hub` mutates **only** managed server keys (using `toml_edit` for Codex and strict RFC 8259 JSON patching for Antigravity, resolving `realpath()` so `~/.gemini/antigravity/mcp_config.json`'s symlink is preserved). Hand-added and app-managed servers (`node_repl`) remain untouched. |
| **Global Instructions** | **Fenced managed blocks** (`<!-- agent-hub:begin -->` ... `<!-- agent-hub:end -->`) inside `~/.claude/CLAUDE.md`, `~/.codex/AGENTS.md`, and `~/.gemini/GEMINI.md` *(v0.2)*. | Symlinking one file across all 3 loses harness-specific appendices and clashes with Claude's `CLAUDE.md`-first precedence (`v2.1.277+`). HTML comments are stripped from prompt tokens by Claude Code and ignored visually in Markdown. | Everything above and below the fence markers (including any existing user-authored blocks) is preserved. If markers do not exist yet, `agent-hub` appends the fenced block cleanly at the end. |
| **Legacy SSE / Header Bridge (Optional)** | **Stateless per-server stdio shim** (`agent-hub bridge-http <id>`) only when required. | Gives Antigravity support for legacy SSE endpoints or zero-disk-secret dynamic HTTP headers without running an always-on gateway daemon. | Opt-in per server (`antigravity_mode = "stdio-bridge"`). |

**Dry-run and backup guarantees:**
- `agent-hub sync --dry-run` computes the full reconciliation plan and prints a unified color diff with all resolved secret values masked as `<REDACTED:keychain://...>`, exiting `0` (no changes) or `2` (changes pending).
- Every mutating `sync`, `adopt`, or `rollback` acquires `.state/lock` (`flock`), snapshots modified target files into `.state/backups/<UTC-timestamp>/` with `0600` permissions, writes temp files in the resolved target directory (`fsync` + atomic `rename` onto the real path, never clobbering symlinks), and `agent-hub rollback` restores the previous snapshot in one command.

### 3.3 Secrets Architecture & Trade-Offs (`[Inference / Design]`)

**Hard invariant:** Plaintext tokens, API keys, and auth headers are **never** stored in `~/.agent-hub/mcp.toml` or `hub.toml`. Instead, `mcp.toml` references typed secret URIs:
- `keychain://agent-hub/<server>/<key>` (stored in macOS Login Keychain via `agent-hub secret set <server>/<key>`, reading stdin silently via `security-framework`).
- `op://<vault>/<item>/<field>` (resolved via 1Password CLI `op read` when configured).
- `env://<VAR_NAME>` (resolved from the host environment when explicitly desired).

#### Launch-Time Wrapper vs. Sync-Time Materialization Trade-Offs

| Pattern | How It Works | Pros | Cons / Edge Cases | Recommended Use in `agent-hub` |
| :--- | :--- | :--- | :--- | :--- |
| **1. Launch-time STDIO wrapper** (`agent-hub run-mcp <id>`) | Harness config sets `command = "/usr/local/bin/agent-hub"`, `args = ["run-mcp", "<id>"]`. At server spawn, `agent-hub` reads the applied runtime snapshot, resolves `keychain://` / `env://` into memory, prepends predictable GUI PATHs, and replaces itself via `execvp` (Unix) or Job-Object child spawn (Windows). | **Zero secrets written to any harness file on disk.** Fixes GUI app PATH failures in the same step. `<3 ms` overhead in Rust; `execvp` leaves zero extra wrapper process running on Unix. | Keychain must be unlocked. Wrapping changes `(command, args)`, so Claude's plugin endpoint matcher treats a wrapped entry as distinct from an unwrapped plugin command (handled by skipping plugin-covered harnesses). | **Default for all STDIO servers with secrets** across Claude, Codex, and Antigravity (e.g., `code-index`). Servers with zero secrets emit direct `command`/`args`. |
| **2. Launch-time HTTP `headersHelper`** (`agent-hub mcp-headers <id>`) | Claude (`"headersHelper"`) and Codex (`http_headers_helper`) invoke `agent-hub mcp-headers <id>`, which prints `{ "Authorization": "Bearer ..." }` on stdout and exits. | **Zero secrets on disk** in `~/.claude.json` and `~/.codex/config.toml`. Both Claude and Codex automatically re-run the helper on HTTP `401`/`403`, supporting short-lived or rotated tokens without restarting the harness! | **Not supported by Antigravity** (`mcp_config.json` has no `headersHelper`). On Linux, Codex requires `http_headers_helper_env_vars` to pass D-Bus session variables. | **Default for remote HTTP servers with secret headers in Claude Code and Codex** (e.g., `design-system-mcp`; skipped with notice on Antigravity in v0.1). |
| **3. Sync-time materialization** (Antigravity HTTP opt-in, deferred) | Resolves the secret from Keychain and writes the literal header into `~/.gemini/config/mcp_config.json` (`0600`). | Native Streamable HTTP performance in Antigravity with zero extra process. | Antigravity writes its own `.bak` copies of `mcp_config.json`, leaving plaintext secrets in `.bak` files on disk! **Not enabled by default in v0.1.** | **Excluded from v0.1 defaults** (v0.1 skips secret-header HTTP servers on Antigravity rather than writing plaintext). |
| **4. Launch-time STDIO-to-HTTP bridge** (`agent-hub bridge-http <id>`, v0.2) | Antigravity is configured with stdio `command = "agent-hub"`, `args = ["bridge-http", "<id>"]`, proxying JSON-RPC over Streamable HTTP while injecting Keychain headers in memory. | **Zero secrets anywhere on disk or `.bak` files**; also unlocks legacy SSE servers in Antigravity. | Keeps one lightweight Rust proxy process (~3 MB RSS) alive per bridged HTTP server during active Antigravity sessions. | **Deferred to v0.2** to keep v0.1 small and focused. |
| **5. Native OAuth 2.0 passthrough** | `auth = "oauth"` in `mcp.toml` omits static secret headers and lets each harness use its native `/mcp` / `mcp login` OAuth store. | Works natively with CIMD/DCR and browser sign-in (`issue-tracker`). | Initial browser login happens once per harness (3 clicks total). | **Default for OAuth servers** (`issue-tracker`). |

### 3.4 Per-Harness Overrides, Exclusions & Name Normalization (`[Inference / Design]`)

Real multi-harness setups require four override dimensions: (1) enabling a skill or MCP only on selected harnesses, (2) emitting a harness-specific server alias, (3) overriding transport per harness, and (4) preserving rich harness-specific fields (`startup_timeout_sec`, `tools.<tool>.approval_mode`, Antigravity `eager` tools).

Example `mcp.toml` modeling anonymized multi-harness archetypes (with zero secret values):

```toml
schema_version = 1

[defaults]
harnesses = ["claude", "codex", "antigravity"]

# 1. Name + transport override (HTTP OAuth in Claude/Codex; stdio or unified HTTP in Antigravity)
[servers.issue-tracker]
transport = "http"
url = "https://mcp.example-tracker.com/v1/mcp"
auth = "oauth"

[servers.issue-tracker.harnesses.claude]
name = "issue-tracker-http"

[servers.issue-tracker.harnesses.codex]
name = "issue-tracker-http"

[servers.issue-tracker.harnesses.antigravity]
name = "issue-tracker-stdio"
transport = "stdio"
command = "npx"
args = ["-y", "mcp-remote", "https://mcp.example-tracker.com/v1/mcp"]

# 2. Shared STDIO server with Keychain secrets (emits `agent-hub run-mcp code-index` on all 3)
[servers.code-index]
transport = "stdio"
command = "code-index-mcp"
secret_env = { API_TOKEN = "keychain://agent-hub/code-index/api_token" }

# 3. Remote HTTP server with secret headers (headersHelper on Claude/Codex; skipped on Antigravity in v0.1)
[servers.design-system-mcp]
transport = "http"
url = "https://mcp.design-example.invalid/mcp"
secret_headers = { Authorization = "keychain://agent-hub/design-system-mcp/auth_header" }

# 4. 3-way asymmetry: Claude uses native plugin, Codex uses localhost HTTP, Antigravity uses npx stdio
[servers.mobile-profiler]
harnesses = ["codex", "antigravity"] # Excluded on Claude because native plugin already serves it

[servers.mobile-profiler.harnesses.codex]
transport = "http"
url = "http://127.0.0.1:43110/mcp"

[servers.mobile-profiler.harnesses.antigravity]
transport = "stdio"
command = "npx"
args = ["-y", "@example/mobile-profiler-mcp"]

# 5. Harness-specific server with rich Codex tool/timeout metadata preserved losslessly
[servers.binary-analyzer]
harnesses = ["codex"]
transport = "stdio"
command = "node"
args = ["/opt/tools/binary-analyzer/mcp.mjs"]
startup_timeout_sec = 30
tool_timeout_sec = 450

[servers.binary-analyzer.harnesses.codex.tools]
decompile = { approval_mode = "approve" }
```

And `hub.toml` handles external skill mounts and the two distinct per-skill invocation policies cleanly:

```toml
schema_version = 1
enabled_harnesses = ["claude", "codex", "antigravity"]

# External tool-managed skill directories: mounted by reference, never copied or mutated in place
[[skills.external_sources]]
id = "gui-driver"
path = "~/.local/share/gui-driver/skills"

[[skills.external_sources]]
id = "dev-kit"
path = "~/.local/share/dev-kit/skills"

# Per-skill harness targeting and orthogonal invocation policies
[skills.overrides.ui-layout-audit]
harnesses = ["antigravity"] # UI layout inspection skill enabled only in Antigravity

[skills.overrides.deploy-prod]
manual_only = true # Claude `disable-model-invocation: true` + Codex `allow_implicit_invocation: false` (lossy on AGY)

[skills.overrides.internal-context]
hide_from_menu = true # Claude `user-invocable: false` + Antigravity `disable-slash-command: true` (lossy on Codex)
```

**How per-harness skill exclusions are enforced cleanly:**
- Because Codex and Antigravity both read `~/.agents/skills/`, if a skill is enabled for **Codex + Claude** (`harnesses = ["claude", "codex"]`, excluded from Antigravity), `agent-hub` links it into `~/.claude/skills/` and `~/.agents/skills/`, omits it from `~/.gemini/config/skills/`, and adds its name to `~/.gemini/config/skills.json` `exclude = [...]` so Antigravity ignores the `~/.agents/skills/` link.
- Conversely, if a skill is enabled for **Antigravity only** (`harnesses = ["antigravity"]`), `agent-hub` links it only into `~/.gemini/config/skills/` (omitting `~/.agents/skills/` and `~/.claude/skills/`), so neither Codex nor Claude sees it.
- If a skill is enabled for **Antigravity + Claude** (excluded from Codex), `agent-hub` links it only into `~/.claude/skills/` and `~/.gemini/config/skills/` (skipping `~/.agents/skills/`), so Codex never scans it (or adds `[[skills.config]] enabled = false` in `~/.codex/config.toml` if present in `~/.agents/skills/`).

### 3.5 One-Command Import & Migration (`agent-hub adopt`) (`[Inference / Design]`)

`agent-hub adopt` bootstraps `~/.agent-hub/` from the live three-harness machine state in four deterministic phases (dry-run report first, written only on confirmation):

1. **Skill Discovery & Symlink Graph Untangling:**
   - Scans `~/.claude/skills`, `~/.agents/skills`, `~/.codex/skills`, `~/.gemini/config/skills`, `~/.gemini/skills`, and `~/.gemini/antigravity-cli/skills`.
   - Resolves `realpath()` on every entry:
     - Skills resolving outside the harness roots (such as `~/.local/share/gui-driver/skills/*` and `~/.local/share/dev-kit/skills/*`) are registered automatically as `[[skills.external_sources]]` in `hub.toml` so external tool updates keep flowing without copying.
     - Cross-pointing symlinks between `~/.claude/skills` and `~/.agents/skills` are collapsed to their single real folder, and **dangling symlinks** (12 on the audited workstation) are flagged for safe cleanup.
     - System/reserved folders (`.system` in `~/.codex/skills`, `synced/` and `.trash` in `~/.claude/skills`) are skipped automatically.
   - Computes v2 directory tree SHA-256 digests across all copies of each skill name:
     - **Identical copies** (18 skills on the audited workstation) auto-merge silently into `skills/<name>/` (preserving any `agents/openai.yaml` from `~/.codex/skills/<name>/`).
     - **Drifted copies** (9 skills on the audited workstation) generate a side-by-side unified diff report showing file sizes, modification timestamps, and line diffs so the user chooses which variant wins.
   - Archives retired duplicate copies in `~/.codex/skills/` and CLI-only duplicates in `~/.gemini/skills/` safely.

2. **MCP Server Grouping, App-Managed Filtering & Secret Extraction:**
   - Parses `~/.claude.json` (`mcpServers`), `~/.codex/config.toml` (`[mcp_servers.*]`), and `~/.gemini/config/mcp_config.json` (`mcpServers`), plus active plugin manifests (`enabledPlugins`, `[plugins]`, `~/.gemini/config/config.json`).
   - Skips app-managed internal entries (such as Codex `node_repl`) by default and matches servers by exact key in v0.1 (`code-index`, `context7`, `gui-driver`, `design-system-mcp`, `mobile-profiler`), preserving their existing harness targets.
   - Flags plugin endpoint overlaps (for example, when `mobile-profiler` is already supplied by an active Claude plugin, excluding Claude so duplicate processes never spawn).
   - Detects secret-bearing fields (`headers.Authorization`, `http_headers`, `env.*TOKEN*`, `*KEY*`, `*SECRET*`, plus inline URL/arg secrets): migrates supported `env`/header secrets directly into the OS credential store (`keychain://agent-hub/<server>/<key>`) first without ever printing values, and leaves inline URL/arg-secret servers unmanaged with a warning rather than copying tokens into git-trackable `mcp.toml`.

3. **Instructions Extraction *(v0.2)*:**
   - Inspects `~/.claude/CLAUDE.md`, `~/.codex/AGENTS.md`, and `~/.gemini/GEMINI.md`, extracts common prose into `instructions/shared.md`, and keeps harness-specific sections outside the managed fence.

4. **Verification Snapshot:**
   - Records secret-free URI references in the local rollback journal, runs `agent-hub sync`, and verifies `agent-hub status` returns exit code `0`.

### 3.6 Drift Detection (`status` & `doctor`), `watch` & Automation (`[Inference / Design]`)

- **`agent-hub status` (fast `<25 ms` read-only check; `--json` supported):**
  - Verifies every managed skill symlink resolves to its expected hub/external target and checks v2 tree hashes.
  - Parses the three MCP config files and compares managed server ASTs against `.state/manifest.json`, **plus** lists any new *unmanaged* skills or MCP servers added directly through a harness CLI/UI since the last sync (`UNMANAGED: codex has [mcp_servers.new_tool]; run 'agent-hub adopt --only new_tool' to import`).
  - Exit codes: `0` = all managed targets clean, `1` = parse/config error, `2` = drift or pending changes detected.

- **`agent-hub doctor` (deep validation & environment audit):**
  - **Schema & frontmatter checks:** Verifies every `SKILL.md` has `name` and `description` (<= 1,024 chars), body <= 24,000 bytes (Antigravity preload limit), and flags any Antigravity `rules/*.md` missing `trigger:` frontmatter.
  - **Context budget checks:** Estimates combined skill + rule + MCP metadata sizes against Claude's 1% listing cap, Codex's 2% cap (and warns if Codex `0.176.0+` `omit_skill_descriptions` is hiding descriptions), and Antigravity's 20,000-token customization budget.
  - **Symlink & shadow checks:** Confirms `~/.gemini/antigravity/*` -> `~/.gemini/config/*` symlinks remain intact, checks for broken symlinks, and warns if legacy `~/.codex/skills/` or CLI-only `~/.gemini/skills/` entries shadow managed skills.
  - **Secret & binary checks:** Confirms every `keychain://`, `op://`, and `env://` URI resolves (without printing values) and every stdio `command` exists on the normalized macOS `PATH`.
  - **Plugin collision & dependency checks:** Warns if a managed MCP server duplicates an active Claude/Codex/Antigravity plugin, or if an enabled skill references an MCP server (`agents/openai.yaml` `dependencies.tools`) disabled on that target.
  - **Optional live probe (`agent-hub doctor --probe [<server>]`):** Spawns stdio servers (via `run-mcp`) or sends an authenticated initialize check to HTTP servers with a 5-second timeout to verify live startup.

- **Optional `watch` vs. IDE/CI Automation:**
  - Because skills are symlinked, **90% of day-to-day edits (`SKILL.md`, `scripts/`, `references/`) require zero re-sync or daemon**: changes appear immediately across all three harnesses.
  - Re-running `agent-hub sync` is only needed after editing `hub.toml`, `mcp.toml`, or adding/removing a skill directory.
  - Rather than a bidirectional newest-`mtime` daemon (which caused dangerous overwrite races in `agent-rules-sync`), `agent-hub watch` (v0.2) is an optional **strictly one-way** file watcher (`notify` crate) on hub config files that auto-runs `agent-hub sync` and refuses to overwrite any target file that has unexpected manual drift.
  - **Shell / IDE hook integration:** Any shell prompt or multi-agent IDE automation can run `agent-hub status --json` on workspace open; exit code `2` surfaces drift passively without running a permanent daemon.

### 3.7 How Native Plugins Fit (and What We Leave Per-Harness) (`[Inference / Design]`)

Native plugins (`.claude-plugin`, `.codex-plugin`, Antigravity `~/.gemini/config/plugins/`) bundle harness-specific capabilities that **should remain per-harness**, not be flattened into `agent-hub`:
- **What stays per-harness:**
  1. **LSP & runtime extension plugins** (Claude language server plugins, Codex `@openai-bundled` app connectors, Antigravity UI sidecars and DevTools extensions).
  2. **Lifecycle hooks** (`settings.json` `"hooks"`, `~/.codex/hooks.json`, `~/.gemini/config/hooks.json`), whose wire protocols, event schemas (Claude snake_case JSON + prompt/agent hooks vs. Codex hash-trusted `mcp_tool` hooks vs. Antigravity synchronous camelCase protojson), and tool names are mutually incompatible.
  3. **Codex Starlark sandbox policies** (`~/.codex/rules/*.rules`) and **harness-specific subagents** (`~/.claude/agents/*.md`, `~/.codex/agents/*.toml`, `~/.gemini/config/agents/*.md`), unless compiled later as an explicit post-v0.1 adapter feature.

- **How `agent-hub` integrates with plugins (Read-Only Endpoint Collision Layer):**
  - `agent-hub` parses `~/.claude/settings.json` (`enabledPlugins` + `~/.claude/plugins/`), `~/.codex/config.toml` (`[plugins]`), and `~/.gemini/config/config.json` + `~/.gemini/config/plugins/*/plugin.json` in read-only mode.
  - When an enabled plugin already serves the same MCP endpoint on a harness (and either the harness does not deduplicate plugins, or `run-mcp` wrapping changes the emitted command on Claude), `agent-hub` excludes that harness by default to prevent duplicate server spawns.

### 3.8 Adapter Interface for Future Harnesses (`[Inference / Design]`)

Adding a new harness requires implementing one declarative Rust trait (`HarnessAdapter`) without changing the core planner, secret resolver, or manifest engine:

```rust
pub trait HarnessAdapter: Send + Sync {
    fn id(&self) -> &'static str; // e.g., "claude", "codex", "antigravity"
    fn capabilities(&self) -> AdapterCapabilities;
    fn detect_installation(&self, home: &Path) -> Result<InstallState>;
    fn discover_existing(&self, scope: Scope) -> Result<DiscoveredHarnessState>;
    fn plan_skills(&self, desired: &[ResolvedSkill], manifest: &Manifest) -> Result<Vec<FsAction>>;
    fn plan_mcp(&self, desired: &[ResolvedMcpServer], manifest: &Manifest) -> Result<ConfigPatch>;
    fn plan_instructions(&self, block: &RenderedBlock, manifest: &Manifest) -> Result<TextPatch>;
    fn explain_lossiness(&self, hub: &HubConfig) -> Vec<LossinessNote>;
}
```

How four likely future targets plug straight into this trait:
1. **Cursor:** Skills symlink to `~/.cursor/skills/<name>`; MCP merges into `~/.cursor/mcp.json` (`mcpServers`; supports `stdio` and Streamable HTTP `url` + `headers`, no `headersHelper` -> reuses `agent-hub run-mcp` and `materialize`/`bridge-http`); instructions sync via `~/.cursor/rules/agent-hub.mdc` (`alwaysApply: true` frontmatter).
2. **Standalone Gemini CLI:** Shares `~/.gemini/settings.json` (`mcpServers`) and `~/.gemini/GEMINI.md` + `~/.gemini/skills/<name>`; adapter reuses key-scoped JSON merge and `run-mcp` stdio secret injection while coordinating `~/.gemini/GEMINI.md` with Antigravity so the fenced block is written once.
3. **OpenCode:** Skills symlink to `~/.config/opencode/skills/<name>` (and/or native `~/.agents/skills/`); MCP merges into `~/.config/opencode/opencode.json` (`mcp` key, where local servers use `type: "local"`, `command: ["cmd", "arg"]` array syntax and remote servers use `type: "remote"`, `url`, `headers`, `{env:VAR}`); instructions write fenced block in `~/.config/opencode/AGENTS.md`.
4. **Git Worktree / Multi-Agent IDE Workspaces:** Project-scope adapters (v0.2+) can link workspace-selected skill subsets into `<worktree>/.agents/skills/` and `<worktree>/.claude/skills/` and expose `agent-hub status --json` for automated drift checks.

### 3.9 CLI Language & Runtime Recommendation (`[Inference / Design]`)

| Criterion | **Rust (Recommended)** | Go | TypeScript / Bun (`--compile`) | Python (`uv` / PyPI) |
| :--- | :--- | :--- | :--- | :--- |
| **Single-binary distribution** | Single static ~5-10 MB binary; zero runtime deps. | Single ~10-16 MB binary; zero runtime deps. | ~60-100 MB embedded Bun runtime binary; signing friction. | Requires Python interpreter / `uv` venv shims (`PATH` fragile in GUI apps). |
| **Startup latency (`run-mcp` & `mcp-headers` hot path)** | **`< 3 ms`** cold start + zero-overhead `execvp` syscall on Unix. | ~8-15 ms (Go runtime/GC init before `syscall.Exec`). | ~35-80 ms (noticeable across 8+ MCP startups & `headersHelper` calls). | ~40-120 ms (slows `headersHelper` & GUI launches). |
| **Comment-preserving TOML & JSON editing** | **`toml_edit`** (gold standard for comment/format-preserving `~/.codex/config.toml` edits) + **`jsonc-parser` / `serde_json`** (key-order-preserving strict JSON edits). | Weakest area: standard Go TOML libraries drop comments or reformat unrelated tables in `~/.codex/config.toml`. | Good (`smol-toml` loses comments). | `tomlkit` preserves comments well, but runtime packaging is fragile. |
| **OS Credential Stores & File Locking** | **`keyring` v4** (`apple-native-keyring-store`, `windows-native-keyring-store`, `zbus-secret-service-keyring-store`) + `flock`/`LockFileEx`. | Needs cgo or shelling out to `/usr/bin/security`. | `keytar` archived; N-API prebuild friction. | `keyring` package or shelling out. |

**Recommendation: Rust.** Because `agent-hub` sits directly inside the process-spawn hot path (`agent-hub run-mcp <id>` and `agent-hub mcp-headers <id>`) launched by GUI apps that do not load interactive shell profiles (`nvm`, `pyenv`, `uv`), a self-contained native binary with `<3 ms` startup and lossless `toml_edit` AST preservation for `~/.codex/config.toml` is a major reliability win.

---

## 4. Historical Initial Risks & Early Scope Notes

> **Superseded by `docs/plan/`:** Sections 4 and 5 of the initial study evolved after product direction shifted from a personal macOS script to a cross-platform open-source tool with an embedded web UI (`React + shadcn/ui on Base UI + Tailwind CSS`). See [../plan/product-plan.md](../plan/product-plan.md), [../plan/architecture.md](../plan/architecture.md), and [../plan/mvp-tasks.md](../plan/mvp-tasks.md) for the current v0.1 decisions, security threat model, and 12-PR vertical-slice plan.
