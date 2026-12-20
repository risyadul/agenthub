# Per-Harness Configuration Surface & Schema Reference

**Audit Date:** 2026-12-18
**Host OS:** macOS (`arm64`)
**Scope:** Claude Code, OpenAI Codex (CLI + Desktop App + IDE Extension), and Google Antigravity (`agy` CLI + Desktop App + Standalone IDE)

This reference documents the exact configuration files, discovery rules, schemas, reload behavior, and anonymized on-disk structures observed for the three active AI coding harnesses audited on 2026-12-18. Every statement is grounded in official vendor documentation retrieved on 2026-12-18 or read-only structural inspection of local configuration keys. Secret values, environment variable values, auth headers, and private workstation/tool identifiers were never recorded (all workstation-specific server and external folder names below use anonymized OSS placeholders).

> **Post-Audit Verification Note (2026-12-18):** Updated to incorporate independent fact-check findings: (1) `agy 1.5.32` `mcp_config.json` is strict RFC 8259 JSON (rejects `//` comments), ignores `"type"`, and fails on empty `"args"`/`"env"` on remote entries; (2) Antigravity `SKILL.md` supports `disable-slash-command: true` (hiding `/` command while keeping autonomous model invocation); (3) Codex supports `$CODEX_HOME/<profile>.config.toml` profile files and `http_headers_helper_env_vars`; (4) whether Antigravity's global loader follows per-skill symlinks inside `~/.gemini/config/skills/` is marked for empirical 3-surface spike verification; and (5) corrected structural audit counts (9 drifted `SKILL.md` files, 18 duplicate copies, 12 dangling symlinks in `~/.claude/skills`, zero overlap between `~/.codex/skills` and `~/.agents/skills` on the audited machine, and the 12 `~/.gemini/skills` entries already mirrored in `~/.gemini/config/skills`).

---

## 1. Versions & Primary Documentation Sources

### Verified Facts

| Harness | Installed CLI Version (On Disk) | Public Release Reference (2026-12-18) | Primary Official Documentation |
| :--- | :--- | :--- | :--- |
| **Claude Code** | `2.1.348 (Claude Code)` | CLI `2.1.348` (`v2.1.277+` `AGENTS.md` fallback behavior referenced in docs) | `https://code.claude.com/docs/en/claude-directory.md`, `skills.md`, `mcp.md`, `memory.md`, `settings.md`, `hooks-guide.md`, `sub-agents.md`, `plugins/overview.md`, `plugins/components.md`, `debug-your-config.md` |
| **OpenAI Codex** | `codex-cli 0.178.0` | CLI `0.178.0` (`0.176.0+` `omit_skill_descriptions` default referenced in docs); shares config with Codex Desktop App and IDE extension | `https://developers.openai.com/codex/llms.txt` indexing `https://learn.chatgpt.com/docs/build-skills.md`, `skills-and-plugins.md`, `extend/mcp.md`, `config-file/config-basic.md`, `config-file/config-reference.md`, `agent-configuration/agents-md.md`, `agent-configuration/rules.md`, `agent-configuration/subagents.md`, `hooks.md`, `plugins.md`, `build-plugins.md` |
| **Google Antigravity** | `agy 1.5.32` | `https://antigravity.google/api/releases.json`: App `2.42.0` (2026-12-17), CLI `1.5.30` public / `1.5.32` installed, Standalone IDE `2.10.0` (2026-12-04), VS Code ext `1.14.0` | `https://antigravity.google/docs/skills.md`, `mcp.md`, `rules.md`, `hooks.md`, `plugins.md`, `build-plugins.md`, `customization-discovery.md`, `subagents.md`, `cli/reference.md`, `migration/claude-code.md`, `migration/codex.md`, plus built-in `agy-customizations` docs |

---

## 2. Cross-Harness Surface Matrix (Verified Facts)

| Dimension | Claude Code (`2.1.348`) | OpenAI Codex (`0.178.0` + Desktop) | Google Antigravity (`agy 1.5.32` / App `2.42.0` / IDE `2.10.0`) |
| :--- | :--- | :--- | :--- |
| **Global Skills Paths** | `~/.claude/skills/<name>/SKILL.md` (plus reserved `~/.claude/skills/synced/` from claude.ai). Does **not** read `~/.agents/skills/`. | `~/.agents/skills/<name>/SKILL.md` (primary user scope) + legacy `$CODEX_HOME/skills` (`~/.codex/skills`), plus `/etc/codex/skills` and bundled `.system`. | `~/.gemini/config/skills/` (all surfaces; `~/.gemini/antigravity/skills` symlinks here on migrated installs), `~/.agents/skills/` (App + CLI `1.5.16+`; omitted from standalone IDE doc table), plus **CLI-only** `~/.gemini/antigravity-cli/skills/` and `~/.gemini/skills/`. |
| **Project Skills Paths** | `<cwd-to-repo>/.claude/skills/<name>/SKILL.md`, nested `<subdir>/.claude/skills/` (lazy on file read), legacy `.claude/commands/*.md`. | `$CWD/.agents/skills` walking up to `$REPO_ROOT/.agents/skills`. | `<workspace-up-to-.git/.jj>/.agents/skills/<name>/SKILL.md` (1-level scan unless `<pkg>/<semver>/SKILL.md` or listed in `skills.json`). |
| **Symlinked Skill Folders** | Supported and deduplicated by real target (`skills.md`). | Supported (`build-skills.md`); macOS sandbox offers `allow_symlinked_codex_home` in `config.toml`. Duplicate names across two scanned roots are **not** deduplicated. | `~/.gemini/antigravity/skills` is a symlink to `~/.gemini/config/skills`; per-skill child symlink following across all 3 Antigravity surfaces is scheduled for empirical verification. |
| **Skill Manifest / Disable Filter** | Disable per skill via `settings.json` `permissions.deny: ["Skill(name)"]`. | Disable via `[[skills.config]]` (`path` or `name`, `enabled = false`) in `config.toml`; optional `agents/openai.yaml` per skill. | `skills.json` in `.agents/` or `~/.gemini/config/` (`entries`, `inherits`, `include_only`, `exclude`; literal matches only, no globs); `disable-slash-command: true` in `SKILL.md` hides `/` command. |
| **Global MCP Config** | `~/.claude.json` top-level `"mcpServers"` object (coexists with ~70 app-state keys and `"projects"` map). | `~/.codex/config.toml` `[mcp_servers.<id>]` tables (plus optional `$CODEX_HOME/<profile>.config.toml` profile files; shared by CLI, Desktop App, and IDE extension). | `~/.gemini/config/mcp_config.json` `"mcpServers"` object (**strict RFC 8259 JSON**; `agy 1.5.32` rejects `//` comments; `~/.gemini/antigravity/mcp_config.json` symlinks here on migrated machines). |
| **Project MCP Config** | Shared `<repo>/.mcp.json` (trust-gated) and local `~/.claude.json` `projects["<abs_path>"].mcpServers` + `disabledMcpServers`. | `<repo>/.codex/config.toml` `[mcp_servers.<id>]` (loaded only for trusted projects). | `<workspace>/.agents/mcp_config.json` `"mcpServers"` (workspace-trust gated). |
| **Supported MCP Transports** | `stdio`, `http` (`streamable-http`), `sse` (deprecated), `ws`, `claudeai-proxy`. **Omitting `"type": "http"` on a `url` entry causes Claude to treat it as `stdio` and skip it.** | `stdio` (`command` set) and Streamable HTTP (`url` set). Inferred from `command` vs `url`; ignores `"type"` if present. | `stdio` (`command` set) and Streamable HTTP (`serverUrl` or `url` set). **Legacy HTTP+SSE is not supported** without a stdio proxy. **Ignores `"type"`, but fails validation on empty `"args"`/`"env"` on remote entries.** |
| **MCP Env & Dynamic Auth** | `${VAR}` and `${VAR:-default}` across `command`, `args`, `env`, `url`, `headers` (strips LLM provider keys from remote URLs/headers); `"headersHelper"` shell command (10s timeout, re-runs on `401`/`403`). | No `${VAR}` string interpolation in TOML. Uses `env`, `env_vars = ["VAR"]`, `bearer_token_env_var = "VAR"`, `http_headers`, `env_http_headers = { Header = "VAR" }`, `http_headers_helper`, and `http_headers_helper_env_vars`. | **No arbitrary OS `${VAR}` interpolation** in standalone `mcp_config.json` and **no `headersHelper`**. Only plugins expand `${PLUGIN_ROOT}`, `${PLUGIN_DATA}`, and prompted `variables`. Supports `"authProviderType": "google_credentials"`. |
| **MCP OAuth** | Native OAuth 2.0 via `/mcp` or `claude mcp login`; tokens in macOS Keychain; optional `oauth.clientId`, `callbackPort`, `authServerMetadataUrl` + `--client-secret` (stored in Keychain). | Native OAuth 2.0 (CIMD + DCR) via `codex mcp login`; `mcp_oauth_credentials_store = "auto" \| "file" \| "keyring"`, `oauth_resource`, `scopes`, `mcp_oauth_callback_port`. | Native OAuth 2.0 (CIMD `https://antigravity.google/oauth/client-metadata.json` + DCR) via `/mcp` Authenticate; tokens stored in `~/.gemini/antigravity/mcp_oauth_tokens.json`; optional `oauth.clientId`/`clientSecret`. |
| **Global Instructions** | `~/.claude/CLAUDE.md` + `~/.claude/rules/**/*.md`. | `~/.codex/AGENTS.override.md` else `~/.codex/AGENTS.md`. | `~/.gemini/AGENTS.md`, `~/.gemini/GEMINI.md`, `~/.gemini/config/AGENTS.md`, `~/.gemini/config/GEMINI.md`, plus `~/.gemini/config/rules/*.md` + `rules.json`. |
| **Project Instructions & Rules** | `CLAUDE.md` or `.claude/CLAUDE.md`, `CLAUDE.local.md`, `.claude/rules/**/*.md` (optional `paths:` YAML array). Since `2.1.277`, reads `AGENTS.md` **only if no `CLAUDE.md` or `CLAUDE.local.md` exists** in CWD or ancestors. | Root-to-CWD `AGENTS.override.md` else `AGENTS.md` else `project_doc_fallback_filenames`, capped at `project_doc_max_bytes` (32 KiB default). Note: `~/.codex/rules/*.rules` are **Starlark command sandbox policies**, not prompt prose. | `AGENTS.md`, `GEMINI.md`, `.agents/AGENTS.md`, `.agents/GEMINI.md` walking up to VCS root, plus flat `.agents/rules/*.md` (**requires** `trigger:` frontmatter or file is silently dropped; 24,000-byte per-file cap; 20,000-token total rules budget). |
| **Hooks** | Inside `settings.json` / `settings.local.json` under `"hooks"` (`command`, `http`, `prompt`, `agent` handlers; 20+ lifecycle events). | `~/.codex/hooks.json` and `.codex/hooks.json` (`command` and `mcp_tool` handlers; hash-trusted via `/hooks`). | `~/.gemini/config/hooks.json`, `.agents/hooks.json`, `<plugin>/hooks.json` (top-level keys are hook group names; synchronous `command` only; strict camelCase protojson; fails open). |
| **Plugins** | `.claude-plugin/plugin.json`, enabled in `settings.json` `enabledPlugins`, cached in `~/.claude/plugins/`. | `.codex-plugin/plugin.json`, `.claude-plugin/plugin.json`, and Agent Plugins 1.0 `.agents/plugins/marketplace.json`; enabled in `config.toml` `[plugins."name@mkt"]`. | `plugin.json`, `.antigravity-plugin/plugin.json`, or `agent-plugins.org` 1.0/1.1 (`com.google.antigravity/mcp_config.json` overlay); installed in `~/.gemini/config/plugins/`, toggled in `~/.gemini/config/config.json`; `agy plugin import claude\|gemini`. |
| **Custom Subagents** | Markdown with YAML frontmatter in `~/.claude/agents/*.md` and `.claude/agents/*.md`. | **TOML** files in `~/.codex/agents/*.toml` and `.codex/agents/*.toml` (`name`, `description`, `developer_instructions`). | Markdown with YAML frontmatter in `~/.gemini/config/agents/*.md` and `.agents/agents/*.md` (Antigravity-specific tool names; misspelled tools can hang subagent startup). |

---

## 3. Skills Discovery, Frontmatter & Size Limits

### 3.1 Discovery Precedence & Hidden Traps (Verified Facts)

1. **Claude Code (`https://code.claude.com/docs/en/skills.md`, `claude-directory.md`):**
   - Precedence: Enterprise managed > Personal (`~/.claude/skills/<name>/SKILL.md`) > Project (`.claude/skills/<name>/SKILL.md`) > Plugin (`<plugin>:<skill>` namespaced).
   - Walks ancestor directories from CWD to repo/worktree root for `.claude/skills/`; lazily discovers nested `<subdir>/.claude/skills/` only when Claude reads files inside `<subdir>`.
   - Legacy `.claude/commands/<name>.md` still registers `/name`; if a skill and command share a name, `SKILL.md` wins.
   - `~/.claude/skills/synced/` holds skills synced from `claude.ai`; a local `~/.claude/skills/<name>` overrides `synced/<name>`.
   - Symlinked skill directories are officially supported and deduplicated by resolved real path.

2. **OpenAI Codex (`https://learn.chatgpt.com/docs/build-skills.md`, `skills-and-plugins.md`, `config-file/config-reference.md`):**
   - Official scan locations: Repo `$CWD/.agents/skills` up to `$REPO_ROOT/.agents/skills`, User `$HOME/.agents/skills`, Admin `/etc/codex/skills`, System bundled (`~/.codex/skills/.system`).
   - Legacy `$CODEX_HOME/skills` (`~/.codex/skills`) is still scanned on existing installs.
   - **No cross-root deduplication:** `build-skills.md` explicitly states that if two skills in different locations share the same `name`, Codex does **not** merge or override them; **both appear in skill selectors and `/` menus**.
   - **`0.176.0+` description omission:** `skills-and-plugins.md` notes that starting in Codex CLI `0.176.0`, `[features] omit_skill_descriptions` defaults to `true`, sending **only skill names and file paths** (omitting `description`) in the initial prompt catalog unless `omit_skill_descriptions = false` is set in `config.toml`.

3. **Google Antigravity (`https://antigravity.google/docs/skills.md`, `customization-discovery.md`):**
   - Workspace scope (`.agents/skills/`) overrides global scope on name collision.
   - Within global scope across all surfaces, `~/.gemini/config/skills/` takes precedence over `~/.agents/skills/`.
   - **Surface split trap:**
     - `skills.md` documents that `~/.gemini/skills/` and `~/.gemini/antigravity-cli/skills/` are **loaded only by `agy` CLI** (at highest CLI priority, bypassing `skills.json` `exclude` filters) and are **never read by Antigravity Desktop App**.
     - Furthermore, the standalone IDE table in `skills.md` lists `~/.gemini/config/skills/` for global IDE skills without `~/.agents/skills/`, whereas App and CLI (`v1.5.16+`) load both `~/.gemini/config/skills/` and `~/.agents/skills/`.
   - **Migrated directory symlink on disk:** On this machine, `~/.gemini/config/.migrated` exists, and `~/.gemini/antigravity/skills` is a symlink pointing to `~/.gemini/config/skills`.

### 3.2 `SKILL.md` Frontmatter & Companion File Matrix (Verified Facts)

All three harnesses adopt the Agent Skills (`agentskills.io`) `SKILL.md` format (YAML frontmatter + Markdown body, optional `scripts/`, `references/`, `assets/`), and all three ignore unrecognized YAML keys during local loading.

| Field / Feature | Claude Code | OpenAI Codex | Google Antigravity |
| :--- | :--- | :--- | :--- |
| `name` | Optional (defaults to directory name; lowercase letters, digits, hyphens, max 64 chars). | **Required** in frontmatter (`build-skills.md`). | Optional (defaults to directory name; lowercase hyphen-case recommended). |
| `description` | Recommended; combined `description` + `when_to_use` truncated at **1,536 chars**. | **Required** in frontmatter; omitted from initial CLI prompt in `0.176.0+` unless `omit_skill_descriptions = false`. | **Required** in frontmatter (`skills.md`) for semantic routing. |
| **Disable auto-trigger (manual-only)** | `disable-model-invocation: true` in `SKILL.md` frontmatter. | `agents/openai.yaml` -> `policy.allow_implicit_invocation: false` (does **not** read `disable-model-invocation`). | Not supported; enabled skills always remain available for autonomous semantic routing. |
| **Hide from `/` menu (background-only)** | `user-invocable: false` in `SKILL.md` frontmatter. | Not supported in `SKILL.md` or `agents/openai.yaml`. | `disable-slash-command: true` in `SKILL.md` frontmatter (`skills.md`: hides `/` command while keeping autonomous model use). |
| **Harness-only frontmatter** | `when_to_use`, `argument-hint`, `arguments`, `allowed-tools`, `disallowed-tools`, `model`, `effort`, `context: fork`, `agent`, `background`, `hooks`, `paths`, `shell`. | Minimal `SKILL.md` (`name`, `description`); UI metadata (`interface.*`), `policy.*`, and `dependencies.tools` live in `agents/openai.yaml`. | Minimal `SKILL.md` (`name`, `description`) plus optional standard `license`, `compatibility`, `metadata`. |
| **Prompt & file size budgets** | Combined skill listing capped at **1% of context window** (8,000-char fallback) or `SLASH_COMMAND_TOOL_CHAR_BUDGET`; full body loaded on invocation. | Combined skill listing capped at **2% of context window** (8,000-char fallback) or `skills.max_context_tokens`. | Body preloaded up to **24,000 bytes** on trigger; `read_file` capped at **800 lines / 46,080 bytes** per read; **20,000-token** shared budget across user skills, subagents, workflows, and MCP tools. |

### 3.3 Translation Inference for `agent-hub`

- **[Inference]** A single canonical skill directory `~/.agent-hub/skills/<name>/` with `SKILL.md` (containing `name` and `description` <= 1,024 chars, body <= 24 KB / 500 lines) works across all three harnesses via directory symlinks without transforming `SKILL.md`.
- **[Inference]** Because manual-only invocation and hiding from the `/` menu are distinct concepts across harnesses, `agent-hub` must model two separate policies: `manual_only` (Claude `disable-model-invocation: true` + Codex `allow_implicit_invocation: false`; lossy on Antigravity) and `hide_from_menu` (Claude `user-invocable: false` + Antigravity `disable-slash-command: true`; lossy on Codex).
- **[Inference]** Linking skills into **both** `~/.agents/skills/<name>` (for Codex + Antigravity App/CLI) and `~/.gemini/config/skills/<name>` (for Antigravity standalone IDE parity, where `~/.gemini/config/skills/` cleanly overrides `~/.agents/skills/` without duplicating entries in Antigravity), while retiring duplicate copies in `~/.codex/skills/` and `~/.gemini/skills/`, eliminates Codex duplicate-menu bugs and Antigravity App-vs-CLI/IDE drift.

---

## 4. MCP Configuration Schemas & Field Translation

### 4.1 Exact Schema Comparison (Verified Facts)

| Capability | Claude Code (`~/.claude.json` -> `mcpServers.<id>`) | Codex (`~/.codex/config.toml` -> `[mcp_servers.<id>]`) | Antigravity (`~/.gemini/config/mcp_config.json` -> `mcpServers.<id>`) |
| :--- | :--- | :--- | :--- |
| **File Format** | Strict JSON (shares file with Claude app state & `projects`). | TOML (shares file with model, sandbox, plugins, projects; optional `<profile>.config.toml`). | **Strict JSON** (`agy 1.5.32` rejects `//` comments). |
| **STDIO Transport** | `"type": "stdio"` (optional for stdio), `"command": "..."`, `"args": [...]`, `"env": {...}`. | `command = "..."`, `args = [...]`, `env = {...}`, `env_vars = ["..."]`, `cwd = "..."`. | `"command": "..."`, `"args": [...]`, `"env": {...}`, `"cwd": "..."`. |
| **Streamable HTTP Transport** | `"type": "http"` (**mandatory**; omitting causes stdio parse failure), `"url": "https://..."`, `"headers": {...}`, `"headersHelper": "..."`. | `url = "https://..."`, `http_headers = {...}`, `env_http_headers = { Header = "ENV_VAR" }`, `bearer_token_env_var = "ENV_VAR"`, `http_headers_helper = "..."`, `http_headers_helper_env_vars = ["..."]`. | `"serverUrl": "https://..."` (also accepts `"url"`), `"headers": {...}`. **Ignores `"type"`, but must NOT include empty `"args"`/`"env"`.** |
| **Legacy SSE Transport** | `"type": "sse"` (deprecated in docs) + `"url"`. | Not documented as native; Streamable HTTP (`url`) or stdio proxy. | **Explicitly unsupported** (`mcp.md`); requires stdio proxy (`mcp-remote` / `mcp-proxy`). |
| **Enable / Disable Toggle** | Remove entry or add name to `projects[path].disabledMcpServers`. | `enabled = true \| false`, `required = true \| false`. | `"disabled": true \| false`. |
| **Timeouts** | `"timeout"` (milliseconds in JSON / `MCP_TIMEOUT` ms env; `MCP_TOOL_TIMEOUT` ms). | `startup_timeout_sec = 10` (seconds), `tool_timeout_sec = 60` (seconds). | `"timeoutSeconds": 180` (seconds; default 300s connect / 180s call; `-1` disables). |
| **Tool Filtering & Eager/Approval Controls** | Controlled via `settings.json` `permissions` (`mcp__<server>__<tool>`) and `ENABLE_TOOL_SEARCH`. | `enabled_tools = [...]`, `disabled_tools = [...]`, `default_tools_approval_mode`, `[mcp_servers.<id>.tools.<tool>]` (`approval_mode`, `output_token_limit`). | `"enabledTools": [...]`, `"disabledTools": [...]`, `"tools": { "<tool>": { "eager": true, "background": true } }`. |
| **OAuth Configuration** | `"oauth": { "clientId": "...", "callbackPort": 8080, "authServerMetadataUrl": "..." }`; secret via Keychain. | `auth = "oauth" \| "chatgpt"`, `scopes = [...]`, `oauth_resource = "..."`; global `mcp_oauth_credentials_store`. | `"oauth": { "clientId": "...", "clientSecret": "..." }` or `"authProviderType": "google_credentials"`. |

### 4.2 Environment Variable & Secret Resolution Behavior (Verified Facts)

- **Claude Code (`mcp.md`):**
  - Supports `${VAR}` and `${VAR:-default}` across `command`, `args`, `env`, `url`, and `headers` in `.mcp.json` and `~/.claude.json`.
  - Security filter: strips LLM/cloud provider credential variables (such as `ANTHROPIC_API_KEY`) when expanding remote `url` and `headers`.
  - `headersHelper` runs a shell command via `/bin/sh` (10s timeout) returning a flat string-valued JSON object of HTTP headers; re-executed automatically on HTTP `401`/`403` to refresh short-lived credentials.
  - Note for macOS GUI launches: Desktop/IDE launches inherit launchd environment rather than interactive `.zshrc` unless variables come from `settings.json` `"env"` or a wrapper/Keychain helper.
- **OpenAI Codex (`config-reference.md`, `extend/mcp.md`):**
  - Does **not** expand `${VAR}` templates inside TOML strings.
  - STDIO servers inherit a sanitized base OS environment plus explicit `env = { ... }` and passthrough `env_vars = ["VAR1", "VAR2"]`.
  - HTTP servers resolve secrets from environment variables via `bearer_token_env_var = "VAR"` or `env_http_headers = { "X-Api-Key" = "VAR" }`, or dynamically via `http_headers_helper = "<shell cmd>"` (stdout JSON string map, refreshed once per request on `401`/`403`).
- **Google Antigravity (`mcp.md`, `build-plugins.md`):**
  - Standalone `mcp_config.json` performs **no `${ENV_VAR}` interpolation** and has **no `headersHelper`**.
  - STDIO child processes inherit Antigravity's host environment merged with literal `"env": { ... }` values.
  - Remote Streamable HTTP servers (`serverUrl`) only accept literal `"headers": { ... }`, interactive OAuth 2.0 (tokens persisted in `~/.gemini/antigravity/mcp_oauth_tokens.json`), or `"authProviderType": "google_credentials"`.
  - Symlink safety on migrated installs: `~/.gemini/antigravity/mcp_config.json` is a symlink to `~/.gemini/config/mcp_config.json`. Atomic temp-file `rename()` onto `~/.gemini/antigravity/mcp_config.json` would replace the symlink with a regular file and break `~/.gemini/config/mcp_config.json` synchronization unless resolved via `realpath()` first.

---

## 5. Instructions, Rules, Hooks, Plugins & Subagents

### 5.1 Instructions & Rules (Verified Facts)

1. **Claude Code (`memory.md`):**
   - Loads `~/.claude/CLAUDE.md`, ancestor and CWD `CLAUDE.md` or `.claude/CLAUDE.md`, `CLAUDE.local.md`, and all `*.md` recursively under `~/.claude/rules/` and `.claude/rules/` (symlinks supported; optional `paths:` YAML glob array for conditional loading).
   - `@path/to/file.md` imports expand inline up to 4 hops.
   - HTML comments (`<!-- ... -->`) inside `CLAUDE.md` are stripped before injection into model context, making HTML comment markers (`<!-- agent-hub:begin -->` / `<!-- agent-hub:end -->`) zero-token-overhead in Claude Code.
   - `AGENTS.md` compatibility (`v2.1.277+`): Claude reads `AGENTS.md` only when **no** `CLAUDE.md` or `CLAUDE.local.md` exists in the current directory or any parent directory. Because `~/.claude/CLAUDE.md` exists on this machine, Claude relies on `~/.claude/CLAUDE.md` globally.

2. **OpenAI Codex (`agent-configuration/agents-md.md`, `agent-configuration/rules.md`):**
   - Global instructions: `~/.codex/AGENTS.override.md` if non-empty, otherwise `~/.codex/AGENTS.md` (1 file per level).
   - Project instructions: walks from project root down to CWD picking at most one non-empty file per directory (`AGENTS.override.md`, then `AGENTS.md`, then `project_doc_fallback_filenames`), concatenated up to `project_doc_max_bytes` (default `32768` bytes). Does **not** expand `@path` imports.
   - **Critical naming collision:** `~/.codex/rules/*.rules` are **Starlark execution policy files** (`prefix_rule(pattern=[...], decision="allow"|"prompt"|"forbidden")`), **not** Markdown instruction rules.

3. **Google Antigravity (`rules.md`, `customization-discovery.md`):**
   - Global Markdown instructions: `~/.gemini/AGENTS.md`, `~/.gemini/GEMINI.md`, `~/.gemini/config/AGENTS.md`, `~/.gemini/config/GEMINI.md`. (All non-empty files found are loaded; `~/.gemini/GEMINI.md` can carry fenced HTML comment markers cleanly.)
   - Scoped rule directories: `~/.gemini/config/rules/*.md` and `<workspace>/.agents/rules/*.md` (flat 1-level scan unless `rules.json` lists nested paths).
   - **Mandatory frontmatter:** Every file inside `rules/*.md` **must** carry YAML frontmatter specifying `trigger: always_on | model_decision | glob | manual` (`description` required for `model_decision`; `globs` must be a **comma-separated string**, not a YAML list). Files in `rules/` without valid `trigger` frontmatter are **silently ignored**.
   - Import syntax differs from Claude: `@[label](relative/or/abs/path.md)` inlines file content (stripping frontmatter), whereas `@path` only rewrites to an `@/abs/path` reference without inlining.
   - Hard limits: **24,000 bytes** per file; **20,000 tokens** total rules budget (excess dropped lowest-priority first).

### 5.2 Hooks, Plugins & Subagents Incompatibilities (Verified Facts)

- **Hooks are wire-incompatible across all three harnesses:**
  - Claude Code embeds `"hooks"` inside `settings.json` with `command`, `http`, `prompt`, and `agent` hook types and Claude-specific JSON payloads/exit codes (`0` allow/parse JSON, `2` block).
  - Codex uses standalone `hooks.json` (`command` and `mcp_tool` handlers) gated by content-hash user approval in `/hooks`.
  - Antigravity uses `hooks.json` keyed by named hook groups (`command` only, synchronous, fails open, strict camelCase protojson payloads where unknown snake_case fields fail deserialization).
- **Plugins share partial lineage (`agent-plugins.org` / `.claude-plugin`) but divergent runtime wiring:**
  - Claude plugins often bundle LSP servers, Claude-specific hooks, slash commands, and dynamic runtime state (e.g., official cloud/database plugins and language server plugins). Claude deduplicates plugin MCP servers by exact URL or command, with user scope winning over plugin scope (`managedMcpServers` winning overall).
  - Codex plugins (`[plugins."id@marketplace"]`) bundle skills, `.mcp.json`, and `.app.json` connectors (`@openai-bundled`, `@openai-curated`). Codex does not deduplicate user-configured MCP servers against enabled plugins.
  - Antigravity plugins (`~/.gemini/config/plugins/` + `config.json`) bundle skills, `mcp_config.json` (including `eager` tool metadata and UI sidecars), rules, and Antigravity protojson hooks. Antigravity does not deduplicate user-configured MCP servers against enabled plugins.
- **Custom subagents cannot share a raw file without compilation:**
  - Claude (`~/.claude/agents/*.md`) and Antigravity (`~/.gemini/config/agents/*.md`) both use Markdown + YAML frontmatter, but tool identifiers are completely different (`Read, Edit, Bash` in Claude vs `read_file, edit_file, run_command` in Antigravity, where invalid tool names can stall subagent startup).
  - Codex (`~/.codex/agents/*.toml`) uses TOML (`name`, `description`, `developer_instructions`, `model`, `sandbox_mode`).

---

## 6. Live Reload vs. Session Restart Matrix (Verified Facts)

| Artifact | Claude Code (`2.1.348`) | OpenAI Codex (`0.178.0` + Desktop) | Google Antigravity (`agy 1.5.32` / App `2.42.0`) |
| :--- | :--- | :--- | :--- |
| **Skills (`SKILL.md` / symlink add & edit)** | **Live watched** in `~/.claude/skills/` and `.claude/skills/` (fallback `/reload-skills`). | **Live auto-detected** (`build-skills.md`; fallback restart if a new root/skill does not appear). | **Re-read automatically before each turn** (`skills.md`); in `agy` CLI, `/skills reload` refreshes the `/` TUI menu immediately. |
| **MCP Config (`mcpServers` / `[mcp_servers]`)** | **Restart or `/mcp` reconnect** required (`debug-your-config.md` explicitly lists `.mcp.json` and `~/.claude.json` under restart-required). | **Restart / new session required** (Desktop & IDE UI displays a **Restart** prompt after saving `config.toml` MCP edits). | `/mcp` panel reloads `mcp_config.json` and supports per-server **Restart / Enable / Disable / Authenticate** without restarting the app; spawned stdio servers need server restart or new session to pick up command/env edits. |
| **Global Instructions (`CLAUDE.md` / `AGENTS.md` / `GEMINI.md`)** | **Session start** for root `CLAUDE.md` (nested child `CLAUDE.md` / path-scoped rules load on file read). | **Run / session start** (`agents-md.md`: read once at beginning of run). | **Re-read automatically before each turn** (`rules.md`). |
| **Hooks** | **Live watched** in `settings.json` (`claude-directory.md`). | **Restart / `/hooks` trust approval** required when `hooks.json` content hash changes. | Reloaded per execution turn from `hooks.json`. |
| **Plugins** | `/reload-plugins` or session restart. | Restart required after install/toggle (`plugins.md`). | Plugin manager / `agy` session reload (`config.json`). |
| **Subagents** | **Live watched** within seconds (`sub-agents.md`). | Loaded at session/agent spawn from `agents/*.toml`. | Re-read on turn / subagent invocation (`subagents.md`). |

---

## 7. Anonymized On-Disk Structural Audit (Verified Facts, 2026-12-18)

All figures below were collected via a read-only structural script that inspected directory counts, symlink topology, SHA-256 content digests of `SKILL.md` files, and JSON/TOML key counts without reading secret values. Workstation-specific server and directory names are anonymized to neutral open-source placeholders.

### 7.1 Global Skill Directories & Drift Summary

| Path on Disk | Real Path Status | Visible Entries | Composition | Key Observation |
| :--- | :--- | :--- | :--- | :--- |
| `~/.claude/skills` | Real directory (contains hidden `.trash`) | **52** | 16 real dirs, **36 symlinks** (including **12 dangling symlinks** to deleted targets, plus links into `~/.agents/skills`, `~/.local/share/dev-kit/skills`, and `~/.local/share/gui-driver/skills`) | Depends on `~/.agents/skills` and external tool skill folders; accumulates broken links when external tools move. |
| `~/.agents/skills` | Real directory | **44** | 32 real dirs, **12 symlinks** (11 -> `~/.claude/skills`, 1 -> `~/.local/share/gui-driver/skills`) | **Cross-pointing symlinks** (no active cycle): `~/.claude/skills` links some skills into `~/.agents/skills` while `~/.agents/skills` links 11 different skills back into `~/.claude/skills`. |
| `~/.codex/skills` | Real directory (contains hidden `.system`) | **41** | 41 real dirs, **0 symlinks** (38/41 include `agents/openai.yaml`) | All plain copies; zero name overlap with `~/.agents/skills` on this workstation (though Codex does not deduplicate if duplicate names are placed in both roots). |
| `~/.gemini/antigravity/skills` | **Symlink** -> `~/.gemini/config/skills` | **42** (alias) | Points to `~/.gemini/config/skills` | Migrated install (`~/.gemini/config/.migrated` present). |
| `~/.gemini/config/skills` | Real directory | **42** | 36 real dirs, **3 symlinks** (2 -> `~/.agents/skills`, 1 -> `~/.local/share/gui-driver/skills`), 3 loose metadata files (`skills.json`, etc.) | Mostly detached copies that drift from Claude/Codex edits. |
| `~/.gemini/skills` | Real directory | **12** | 11 real dirs, 1 symlink | **CLI-only root** (`skills.md`), though all 12 entries on this workstation also had copies in `~/.gemini/config/skills` and were therefore visible in the Desktop App. |
| `~/.gemini/antigravity-cli/skills` | Real directory | **1** | 1 entry | **CLI-only** directory. |

**Cross-root deduplication metrics across the 5 distinct roots (`~/.claude/skills`, `~/.agents/skills`, `~/.codex/skills`, `~/.gemini/config/skills`, `~/.gemini/skills`):**
- **191** total visible entries resolve to **124** unique skill names (plus **12** dangling symlinks in `~/.claude/skills`).
- Across multi-root skills:
  - **9 skills have drifted `SKILL.md` SHA-256 digests** across roots (content divergence already in progress).
  - **18 skills are byte-identical separate copies** occupying duplicate folders that will drift on the next edit.
  - Remaining shared entries are linked inconsistently across `~/.claude/skills`, `~/.agents/skills`, and external tool directories.

### 7.2 Global MCP Server Definitions (Anonymized Structural Shapes)

| Anonymized Server Archetype | Claude Code (`~/.claude.json` `mcpServers`) | Codex (`~/.codex/config.toml` `[mcp_servers.*]`) | Antigravity (`~/.gemini/config/mcp_config.json` `mcpServers`) | Asymmetry `agent-hub` Must Handle |
| :--- | :--- | :--- | :--- | :--- |
| **Issue Tracker (`issue-tracker`)** | `issue-tracker-http`: `type="http"`, remote `url` (`.../v1/mcp`), OAuth + official plugin enabled | `issue-tracker-http`: remote `url` (`.../v1/mcp`), OAuth | `issue-tracker-stdio`: **stdio** `npx` (3 args, wraps remote endpoint) | **Name mismatch** + **transport difference** (native HTTP OAuth in Claude/Codex vs `npx` stdio wrapper in Antigravity) + plugin overlap. |
| **Code Index (`code-index`)** | `code-index`: `type="stdio"`, local binary, 3 `env` keys | `code-index`: stdio, local binary, 3 `env` keys | `code-index`: stdio, local binary, 3 `env` keys | Identical stdio server + 3 env keys duplicated across 3 files. |
| **Docs Search (`context7`)** | `context7`: `type="stdio"`, `npx`, 2 args | `context7`: stdio, `npx`, 2 args | *(absent)* | Present in Claude & Codex, missing in Antigravity. |
| **Doc Generator (`doc-generator`)** | `doc-generator`: `type="stdio"`, local binary, 2 args | *(absent)* | *(absent)* | Claude-only entry. |
| **GUI Driver (`gui-driver`)** | `gui-driver`: stdio (`type` omitted), binary, 1 arg | `gui-driver`: stdio, binary, 1 arg | *(absent in `mcp_config.json`)* | Present in Claude & Codex, absent in Antigravity MCP config. |
| **Mobile Profiler (`mobile-profiler`)** | *(absent in `mcpServers`; provided by native plugin in `settings.json`)* | `mobile-profiler`: **HTTP** `url` (`http://127.0.0.1:<port>/mcp`) | `mobile-profiler`: **stdio** `npx` (3 args) | **3-way divergence:** Claude plugin vs Codex localhost HTTP vs Antigravity `npx` stdio. |
| **Design Tokens (`design-system-mcp`)** | `design-system-mcp`: `type="http"`, remote HTTPS `url`, **2** `headers` keys + official plugin | `design-system-mcp`: remote HTTPS `url`, `http_headers` (**1** key) + curated plugin | `design-system-mcp`: remote HTTPS `serverUrl`, `headers` (**1** key) | Remote HTTP with **secret auth header(s)** duplicated in plaintext across all 3 config files (plus Antigravity `.bak` copies). |
| **Codex Built-In (`node_repl`)** | *(absent)* | `node_repl`: stdio, 2 args, **19 `env` keys**, `env_vars` (4), `startup_timeout_sec=120` | *(absent)* | **App-written Codex internal entry** (`adopt` must leave unmanaged). |
| **Binary Analyzer (`binary-analyzer`)** | *(absent)* | `binary-analyzer`: stdio `node`, 1 arg, `startup_timeout_sec=30`, `tool_timeout_sec=450`, per-tool `[tools.*]` | *(absent)* | Uses Codex per-tool `[mcp_servers.<id>.tools.*]` approval/limit metadata. |
| **Workspace Ops (`workspace-ops`)** | *(absent)* | `workspace-ops`: stdio binary, per-tool `[tools.*]` | *(absent)* | Uses Codex per-tool `[mcp_servers.<id>.tools.*]` metadata. |

### 7.3 Coexisting Unmanaged State in Shared Config Files (Verified Facts)

- `~/.claude.json` contains **74 top-level keys** (feature caches, UI preferences, tips, OAuth account metadata, and a `projects` dictionary covering **29 project paths**, 3 of which define project-local `mcpServers`). Any whole-file rewrite or formatting pass that drops unknown top-level keys would corrupt Claude Code's local state.
- `~/.codex/config.toml` contains model/effort defaults, `[features]`, `[plugins]` (**12** plugin toggles), `[marketplaces]` (**4** entries), and `[projects]` (**27** project trust levels). Any TOML serializer that discards comments or re-emits the whole file from a partial struct would break Codex trust state and plugin toggles.
- `~/.gemini/config/config.json` (separate from `mcp_config.json`) holds **16** plugin enablement entries and **6** sidecar definitions, while `~/.gemini/config/mcp_config.json` must remain a symlink target from `~/.gemini/antigravity/mcp_config.json`.
