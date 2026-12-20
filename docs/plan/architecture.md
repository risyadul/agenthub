# Technical Architecture: AgentHub (`agenthub`)

**Status:** Final v0.1 Architecture Specification (Owner Decisions Locked — Item 122, 2026-12-20)
**Repository & CLI Binary:** `https://github.com/risyadul/agenthub` · CLI binary `agenthub`
**Target OSes:** macOS (`arm64`, `x86_64`) & Linux (`x86_64`, `arm64`) Supported; Windows (`x86_64`, `arm64`) Beta in v0.1
**Launch Harnesses:** Claude Code, OpenAI Codex, Google Antigravity

This specification details the components, Rust + React/shadcn/Base-UI stack (implementing the approved **Relay 6-screen dashboard**), zero-cookie localhost security model, machine-local `0600` `<data_dir>/secrets.json` credential store (`secret://` + `env://`) and applied runtime snapshot, v0.1 vs. v0.2 OAuth & `bridge-http` split, version-gated adapter trait, mode-preserving CAS writer, universal secret redaction, `agenthub eject`, future memory open questions, and unsigned (`$0`) attestation-backed v0.1 release architecture.

---

## 1. System Components & State Boundaries

`agenthub` ships as **one standalone native executable** backed by five internal Rust crates and a crate-embedded React SPA:

```mermaid
flowchart TB
    subgraph Binary["Single Binary (agenthub)"]
        CLI["CLI Entrypoint (hub-cli -> agenthub)\ninit | sync | status | adopt | eject | doctor | secret | rollback | ui\nrun-mcp | mcp-headers"]
        API["Local HTTP Server (hub-server, axum on 127.0.0.1)\nBearer Header Auth + Host/Origin/Sec-Fetch-Site Guard\nAuto-Shutdown Heartbeat + Crate-Local Embedded Relay UI (ui-dist/)"]
        CORE["Core Engine (hub-core)\nTOML Schema & Version Gating | Mode-Preserving CAS Writer\nUniversal Redactor | Sync, Adopt & Eject Planners"]
        SEC["Secrets Broker (hub-secrets)\nLocal 0600 <data_dir>/secrets.json (secret://)\n+ env:// Provider (keychain://, vault.age & op:// in v0.2+)"]
        ADP["Harness Adapters (hub-adapters)\nClaudeAdapter | CodexAdapter | AntigravityAdapter"]
    end

    BOOT["0600 Local Redirect File\n<data_dir>/run/ui-open-<nonce>.html\n(Unlinked after 1-time exchange, no secret in argv)"]
    UI["Browser Tab (http://127.0.0.1:<port>)\nRelay 6-Screen UI: React + shadcn/ui (Base UI) + Tailwind CSS\nsessionStorage Bearer Token | Zero cookies | Zero external requests"]

    subgraph Disk["Host Filesystem (Strict Config vs Runtime Data Split)"]
        CFG["Config Dir (Git-Trackable, Zero Secrets)\n~/.config/agenthub/ | %APPDATA%\\agenthub\\config\\\nhub.toml, mcp.toml, skills/<name>/SKILL.md"]
        DAT["Runtime Data Dir (Local Only, 0700 / User-SID DACL)\n~/Library/Application Support/agenthub/\n~/.local/share/agenthub/ | %LOCALAPPDATA%\\agenthub\\\nsecrets.json (0600), state.json, applied-mcp.json, process.lock,\nbackups/*.journal.json, run/ui-open-*.html"]
        HAR["Harness Target Files\n~/.claude.json, ~/.claude/skills/\n~/.codex/config.toml, ~/.agents/skills/\n~/.gemini/config/mcp_config.json, ~/.gemini/config/skills/"]
    end

    CLI -->|launches default http browser on 0600 file| BOOT
    BOOT -->|POST /api/v1/auth/exchange| API
    UI <-->|Authorization: Bearer + JSON /api/v1/*| API
    CLI --> CORE
    API --> CORE
    CORE --> SEC
    CORE --> ADP
    CORE <--> CFG
    CORE <--> DAT
    ADP <--> HAR
```

### 1.1 Strict Separation of Git-Trackable Config vs. Local Runtime Data

| Directory Role | macOS | Linux | Windows (Beta) | Contents (`0700` dir / `0600` files on POSIX; Current-User-SID DACL on Windows) |
| :--- | :--- | :--- | :--- | :--- |
| **Config Dir** (Git-trackable) | `~/.config/agenthub/` | `$XDG_CONFIG_HOME/agenthub/` (`~/.config/agenthub/`) | `%APPDATA%\agenthub\config\` | `hub.toml`, `hub.local.toml` (gitignored), `mcp.toml`, `skills/<name>/SKILL.md`. **Zero secrets, zero state, zero backups.** |
| **Data Dir** (Machine-local only) | `~/Library/Application Support/agenthub/` | `$XDG_DATA_HOME/agenthub/` (`~/.local/share/agenthub/`) | `%LOCALAPPDATA%\agenthub\` | **`secrets.json`** (`0600` / Current-User-SID DACL local secret store backing `secret://<server>/<key>` and `secret://backup/<tx_id>/...`; strictly outside `ConfigDir`), `state.json` (ownership & per-key canonical hashes), **`applied-mcp.json`** (last-synced runtime spec read by `run-mcp` / `mcp-headers`; holds only `SecretUri` refs, never secret values), `process.lock`, `backups/<tx_id>.journal.json` (URI-referenced inverse journals), `run/ui-open-*.html` (ephemeral `0600` UI bootstrap). *(Derived `materialized-skills/` wrappers for external mounts are deferred to v0.2.)* |

**Resolve roots before writing.** `HostPaths` ignores empty or relative `XDG_CONFIG_HOME` and `XDG_DATA_HOME` on Linux and uses the defaults above. If Unix `HOME` is unavailable, use `getpwuid_r(geteuid())` and fail closed if the record or its absolute home is missing. When Windows `LOCALAPPDATA` is missing, use `SHGetKnownFolderPath(FOLDERID_LocalAppData)` or fail closed.

Before creating directories or writing any `DataDir` file (including locks, temporary files and backups), resolve both roots and the actual destination with `realpath()`. For a new path, resolve its nearest existing ancestor with `realpath()` and append the remaining normalized segments. Reject unresolved links and compare path components using the filesystem’s case rules. Return `Error::UnsafeDataDirOverlap` if `DataDir` equals or lies beneath `ConfigDir`, or a destination resolves into `ConfigDir`. Verify the resolved `secrets.json` destination separately even when the roots are disjoint. Recheck after directory creation and before replacement, refusing changed links. No writes inside `ConfigDir` on refusal.

### 1.2 Why `run-mcp` and `mcp-headers` Read `applied-mcp.json` (Not Live `mcp.toml`)

If `run-mcp` read `mcp.toml` directly at process spawn, editing `mcp.toml` (or staging changes in `agenthub ui`) would take effect on the next MCP spawn **without** passing through preview, validation, or `sync` apply. Instead:
1. `agenthub sync` (and `adopt` / `rollback`) atomically writes `<data_dir>/applied-mcp.json` (`0600` / user-SID DACL) recording `canonical_data_dir` and `canonical_config_dir` alongside the validated `command`, `args`, `cwd`, non-secret `env`, and `SecretUri` pointers (`secret://` or `env://`) for each active managed server.
2. `agenthub run-mcp <id> --data-dir <canonical_data_dir>` and `agenthub mcp-headers <id> --data-dir <canonical_data_dir>` read **exclusively** from `applied-mcp.json`, resolve `SecretUri` values in memory via `hub-secrets` (from `<data_dir>/secrets.json` or process environment), and execute. Staging edits in `mcp.toml` never mutates live runtime behavior until `sync` is applied.

---

## 2. Stack Selection & Crate-Local UI Embedding

### 2.1 Core + CLI + Server: **Rust**
- **`toml_edit`** preserves comments, whitespace, `[plugins]`, `[projects]`, and `[profiles.*]` in `~/.codex/config.toml`, `hub.toml`, and `mcp.toml`.
- **`jsonc-parser` CST / `serde_json` (`preserve_order`)** patches `~/.claude.json` and emits strict RFC 8259 JSON for Antigravity `mcp_config.json` while preserving 100% of unmanaged keys/values and indentation style.
- **Zero-daemon `0600` local secret store (`hub-secrets` + `CasFileWriter`):** Stores `secret://` values inside `<data_dir>/secrets.json` (`0600` POSIX permissions / Current-User-SID Windows DACL, serialized via `<data_dir>/process.lock`), requiring zero C shared libraries, zero Linux D-Bus Secret Service daemon on headless/WSL setups, and zero macOS Keychain `CDHash` upgrade re-prompts on unsigned v0.1 binaries.
- **`< 3 ms` native binary cold start** sits cleanly in the `run-mcp` (`execvp` / Windows Job Object) and `mcp-headers` hot paths.

### 2.2 Embedded Web Dashboard: **React + shadcn/ui (on Base UI) + Tailwind CSS + Vite (Relay Direction)**
- **Owner-selected UI stack & approved Relay 6-screen design (`ui/`):**
  - **React 19 + TypeScript + Vite**
  - **shadcn/ui configured on Base UI (`@base-ui/react`)** (`shadcn init --base base`) + **Tailwind CSS v4 (`@tailwindcss/vite`)**
  - Implements the approved **Relay 6-screen dashboard** ([`docs/mockups/directions/`](../mockups/directions/)): **Overview**, **Add MCP server**, **Skills**, **Sync review**, **First-run import**, and **Eject servers** dialog (sidebar inventory counts + main view leading with pending sync queue, locally bundled Plus Jakarta Sans + IBM Plex Mono fonts, Light & Dark themes; any real third-party vendor logos in the mockup are replaced with neutral non-trademarked icons before public release).
  - Auto-generated TypeScript API contracts from Rust DTOs via `ts-rs` (`ui/src/api/generated.ts`, verified in CI).
- **Lean & Pinned Frontend Supply-Chain Policy:**
  - Because `agenthub ui` authors MCP `command` definitions, the frontend dependency graph is treated as security-critical:
  - **7-day minimum release age (`minimumReleaseAge: 10080` in `pnpm-workspace.yaml`):** Every npm package resolved into `pnpm-lock.yaml` must have been published for at least 7 days (10,080 minutes). **No `minimumReleaseAgeExclude` exemptions are permitted without explicit maintainer security sign-off** documented in PR review.
  - Exact versions pinned in `pnpm-lock.yaml` (`save-exact=true` in `.npmrc`), built exclusively with `pnpm install --frozen-lockfile` and `ignore-scripts=true` where supported.
  - Runtime bundle kept strictly minimal (`react`, `react-dom`, `@base-ui/react`, `cn`, `class-variance-authority`, `lucide-react` as the pinned SVG icon module, and offline Fontsource font packages; zero runtime telemetry, markdown HTML parsers, third-party brand trademark SVGs, or remote font/CDN loaders).
  - CI runs `pnpm audit --prod` and checks reproducible asset integrity before Rust compilation.
- **Crate-Local UI Embedding (`crates/hub-server/ui-dist/` — No `crates.io` Publishing in v0.1):**
  - **v0.1 does not publish crates to `crates.io`** (shipping instead via GitHub Releases at `https://github.com/risyadul/agenthub`, `install.sh`, `install.ps1`, and `risyadul/homebrew-tap`). Even so, `ui/vite.config.ts` sets `build.outDir = "../crates/hub-server/ui-dist"` (`emptyOutDir: true`) inside `crates/hub-server/` (`#[folder = "ui-dist/"]`) rather than reaching across `../../ui/dist`, keeping the crate self-contained now and ready for future package publishing with zero layout changes.
  - `crates/hub-server/build.rs` enforces two rules:
    1. In release builds (`!cfg!(debug_assertions)` unless `--features headless-no-ui` is explicitly set), `build.rs` fails compilation loudly if `ui-dist/index.html` is absent, guaranteeing a release binary never ships with a missing UI.
    2. In local debug/test builds (`cargo test`), if `ui-dist/` has not been built yet, `build.rs` creates a tiny placeholder `ui-dist/index.html` so Rust-only adapter contributors can run `cargo test` without Node installed.

---

## 3. Local HTTP Server Security & Threat Model (`agenthub ui`)

### 3.1 Explicit Local Threat Model

Because modifying `mcpServers` controls which executables coding agents spawn, `hub-server` defends against four concrete local adversaries:
1. **Malicious external websites open in the same browser:** Attempting cross-origin `fetch`/form CSRF or DNS-rebinding (`evil.attacker -> 127.0.0.1`) against `agenthub ui`.
2. **Untrusted processes or dev servers on other `127.0.0.1:<other_port>` ports:** Under RFC 6265 Section 8.5, browser cookies are **not** isolated by port (a cookie on `127.0.0.1` leaks to every localhost port!), and a local non-browser process that obtains a cookie can forge `Host` and `Origin` headers over raw TCP.
3. **Other local OS user accounts on multi-user Linux/Unix hosts:** Capable of reading `/proc/<pid>/cmdline` (`ps aux`) of browser-opener commands (`xdg-open`) and probing `127.0.0.1:<port>`.
4. **Local containers sharing host loopback** (e.g., `--network=host` or host-gateway bridges) attempting unauthenticated API calls to `127.0.0.1:<port>`.
- *Explicit Out-of-Scope Boundary:* Malware already executing unsandboxed as the **same OS UID / Windows User SID** outside a container (which already has direct OS permission to write `~/.claude.json`, wrap user binaries, and read `0600` files such as `~/.ssh/id_ed25519` or `<data_dir>/secrets.json`; see §4.1).

### 3.2 Six Layered Defenses (Zero Cookies, `0600` File Bootstrap, Auto-Shutdown)

1. **Loopback-Only Socket + Strict `Host` Guard (DNS-Rebinding Defense):**
   - Binds strictly to `127.0.0.1:<ephemeral_port>` (never `0.0.0.0` or `::`).
   - First middleware rejects any request whose `Host` header is not literally `127.0.0.1:<bound_port>` with `421 Misdirected Request` (blocking DNS rebinding before static asset or `/api/v1/*` routing).
2. **Default-HTTP-Browser `0600` Local HTML Bootstrap (Zero Secrets in `argv`, Avoids `.html` Editor Trap):**
   - Passing a `.html` path to generic OS file openers (`open` / `xdg-open` / `start`) opens a code editor instead of a web browser on developer machines where `.html` is associated with VS Code, Sublime Text, or Xcode (a classic Jupyter pitfall).
   - Instead, `agenthub ui` generates a 128-bit single-use, 30-second-TTL `bootstrap_nonce`, writes `<data_dir>/run/ui-open-<id>.html` with **`0600` POSIX permissions** (current-user-SID DACL on Windows), and resolves the user's **default `http`/`https` URL scheme browser application** explicitly:
     - **macOS:** Queries `NSWorkspace` / LaunchServices for the default `http:` handler app bundle and invokes `open -a "<Browser.app>" "file://<data_dir>/run/ui-open-<id>.html"`.
     - **Linux:** Resolves `xdg-settings get default-web-browser` / `gio mime x-scheme-handler/http` to the browser `.desktop` entry's executable and passes `file://<data_dir>/run/ui-open-<id>.html`.
     - **Windows (Beta):** Resolves `HKCU\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\http\UserChoice` (`ProgId`) to the registered browser executable and passes the user-ACL'd `file://` path.
   - In every case, `/proc/<pid>/cmdline` contains only the unreadable `0600` file path, never the nonce! The local HTML file immediately POSTs/redirects to `http://127.0.0.1:<port>/`, where the SPA exchanges `bootstrap_nonce` via `POST /api/v1/auth/exchange` (which immediately invalidates the nonce and unlinks `ui-open-<id>.html`).
   - **Opt-out & headless fallback:** Users can pass `--no-open` or `--browser <app|none>` (or `AGENTHUB_BROWSER=none`) — and `agenthub ui` falls back automatically to `--no-open` whenever no graphical `http` browser resolves — printing `http://127.0.0.1:<port>/` plus a one-time console paste token directly to the user's TTY stdout.
3. **Zero Cookies -> Per-Tab Port-Scoped `sessionStorage` + `Authorization: Bearer` Header:**
   - `hub-server` sets **zero cookies**.
   - `POST /api/v1/auth/exchange` returns a 256-bit random `session_token` (stored in memory in `hub-server` for this process lifetime only).
   - The SPA stores `session_token` in `window.sessionStorage` (strictly isolated by full origin `http://127.0.0.1:<port>`, including port) and sends `Authorization: Bearer <session_token>` (constant-time comparison) on every `/api/v1/*` call.
   - *Second-tab behavior:* Because `sessionStorage` is intentionally scoped per browser tab, opening `http://127.0.0.1:<port>/` manually in a second tab starts unauthenticated and displays a one-time token prompt; running `agenthub ui` again while `hub-server` is already listening reuses the active server and opens a fresh `0600` bootstrap redirect for the new tab (or `agenthub ui --print-token` prints a paste code in the terminal).
4. **`Origin`, `Sec-Fetch-Site`, JSON Content-Type & Zero CORS:**
   - Zero `Access-Control-Allow-*` headers are ever emitted (cross-origin `Authorization` preflights always fail in browsers).
   - Every `/api/v1/*` request with `Sec-Fetch-Site` other than `same-origin` is rejected (`403 Forbidden`).
   - Every mutating request (`POST`, `PUT`, `PATCH`, `DELETE`) requires `Origin: http://127.0.0.1:<port>` and `Content-Type: application/json`.
5. **Background-Safe Automatic Shutdown When Tab Closes or Idles (Enabled by Default):**
   - While open, each authenticated tab sends a heartbeat (`POST /api/v1/auth/heartbeat` with a per-tab `tab_id`) every 30 seconds and sends an explicit close beacon (`navigator.sendBeacon` / `fetch(..., { keepalive: true })` to `POST /api/v1/auth/close`) on `pagehide`.
   - Because Chromium, Safari, and Firefox throttle background-tab timers to `>= 60 s` (and up to several minutes under background tab freezing), `hub-server` separates fast close detection from background heartbeat tolerance:
     1. **Explicit last-tab close:** When `POST /api/v1/auth/close` drops the active tab count to zero, `hub-server` waits **30 seconds** (allowing page reloads to re-register) and then exits cleanly.
     2. **Missed-heartbeat liveness grace:** A silent tab without an explicit close beacon is reaped only after **5 minutes** without a heartbeat, preventing false shutdowns while `agenthub ui` sits in a background tab.
     3. **Inactivity timeout:** `hub-server` also exits after **15 minutes** without user API interaction (configurable via `--idle-timeout <dur>` or `--keep-alive`).
6. **Strict CSP + Write-Only Secrets + Universal Structural Redaction:**
   - CSP: `default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'`.
   - All endpoints live under **`/api/v1/*`**. `SecretValue` does not implement `serde::Serialize`; `POST /api/v1/secrets` is strictly write-only, and every diff/status endpoint runs through the **Universal Structural Redactor** (Section 4.3).

---

## 4. Cross-Platform Secrets (`<data_dir>/secrets.json` + `env://`), Codex Sanitized Env, OAuth Split & Universal Redaction

### 4.1 Credential Backends in v0.1 (`hub-secrets`) & Local `0600` Security Trade-Off

`mcp.toml`, `applied-mcp.json`, and rollback journals store only typed `SecretUri` strings (valid server IDs and secret keys match **`^[a-zA-Z0-9_-]{1,64}$`**):
- `secret://<server>/<key>` (plus `secret://backup/<tx_id>/<harness>/<server>/<key>` for rollback journals): Backed by a machine-local JSON map at **`<data_dir>/secrets.json`**:
  - **Strict isolation from Git:** Lives in `DataDir` (`~/Library/Application Support/agenthub/secrets.json` on macOS, `~/.local/share/agenthub/secrets.json` on Linux, `%LOCALAPPDATA%\agenthub\secrets.json` on Windows), strictly outside Git-trackable `ConfigDir` (`~/.config/agenthub/`). Apply the §1.1 guard before opening the store or creating the lock. Refuse a linked `secrets.json` that resolves outside the validated data root or inside `ConfigDir`.
  - **Mode/ACL enforcement & atomic writes:** Parent `<data_dir>` is enforced as `0700` and `secrets.json` is written atomically via `CasFileWriter` under `<data_dir>/process.lock` with **`0600` POSIX permissions from temp-file birth** (`.agenthub-tmp-*`) or a **Current-User-SID Windows DACL** (removing inherited broad ACEs). `hub-secrets` verifies ownership and `0600` / user-SID DACL before every read or write and **fails closed** (`Error::InsecureSecretStorePermissions`) if strict permissions cannot be enforced.
  - **Zero external daemon or signing coupling:** Works identically on macOS, Windows, desktop Linux, and headless Linux / SSH / WSL without requiring a running D-Bus `org.freedesktop.secrets` daemon or Apple Developer ID signing to avoid macOS Keychain `CDHash` upgrade prompts.
- `env://<VAR_NAME>`: Resolves directly from the process environment in memory at runtime (never written to `secrets.json`). Fail closed on a missing or empty value before spawning a process or emitting headers. Never substitute an empty string.
- **Honest Local `0600` Security Trade-Off (v0.1 vs. v0.2+ Backends):**
  - During ordinary `sync`, `adopt`, `status` and `ui` flows, AgentHub writes no new plaintext credentials to harness files. Existing unmanaged entries can contain plaintext. See §6.4 for two confirmed exceptions and their backup risks. The store protects managed credentials against other local OS users, Git commits, `.bak`/`.recovery` harness backup leaks, CLI diff output, and browser/HTTP exposure, relying on OS multi-user file ACLs (`0600` / user-SID DACL) plus full-disk encryption at rest (macOS FileVault, Windows BitLocker, Linux LUKS) — the same local security boundary used by `~/.ssh/id_ed25519`, `~/.aws/credentials`, and `~/.config/gh/hosts.yml`.
  - Unlike a separately locked OS Keychain or a biometric/passphrase-gated vault, any unsandboxed process already executing as the **same OS UID / Windows User SID** can read `<data_dir>/secrets.json` directly while the disk is unlocked. As defined in §3.1, unsandboxed same-UID malware is already out-of-scope (since it can directly modify `~/.claude.json` `mcpServers` commands or user binaries). Optional **OS Keychain (`keychain://`)**, **`vault.age`** passphrase-encrypted storage, and **1Password CLI (`op://`)** backends move cleanly to **v0.2+** behind the same `SecretStore` trait.

### 4.2 Process & Header Injection, Codex Sanitized Env & v0.1/v0.2 OAuth + `bridge-http` Split

1. **STDIO Servers (`agenthub run-mcp <id> --data-dir <canonical_data_dir>`):**
   - Reads `<data_dir>/applied-mcp.json`, normalizes GUI `PATH`, resolves `secret_env` (`secret://` from `<data_dir>/secrets.json` and `env://` from process env) in memory, zeroizes secret buffers before exec, and launches the target binary via `execvp` on macOS/Linux or a kill-on-close Windows Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) on Windows. *(`secret_args` CLI flag templating is deferred to v0.2 because placing secrets into `argv` exposes them to local process listings; servers requiring secrets in CLI `args` remain unmanaged with a warning in v0.1.)*
2. **HTTP Servers on Claude Code & Codex (`agenthub mcp-headers <id> --data-dir <canonical_data_dir>`):**
   - Emits `"headersHelper"` in `~/.claude.json` and `http_headers_helper` in `~/.codex/config.toml` (properly shell-quoted per OS, tested with spaces in `%USERPROFILE%` on Windows in Spike B), resolving `secret_headers` from `<data_dir>/applied-mcp.json` + `<data_dir>/secrets.json` and printing a JSON header map to stdout.
3. **Bind both helpers to the sync-time store.**
   - All adapters emit the validated, non-secret `--data-dir <canonical_data_dir>` argument. Use separate argv elements for STDIO. Where a harness expects a shell command, quote the executable and each argument for the OS and actual shell. Spike B checks spaces in both paths.
   - At launch, require a non-empty absolute canonical path. Reject overlap with `ConfigDir` under §1.1. Open only that directory’s `applied-mcp.json`, verify its `canonical_data_dir` equals the argument and resolved root, and repeat the overlap check against the recorded `canonical_config_dir`. Reject absent or mismatched metadata, redirected files and unresolved roots before reading credentials. Never retry with the parent environment’s default store.
   - Codex sanitizes both launch environments. Forward the names referenced by `env://` in `env_vars` for STDIO and `http_headers_helper_env_vars` for HTTP. Forwarding cannot recover an unset variable. If any required value is absent or empty, exit with a redacted error, no child and no header output.

4. **v0.1 vs. v0.2 OAuth & Antigravity `bridge-http` Split:**
   - **v0.1 (Native Per-Harness OAuth Passthrough + Safe Skip on Antigravity `secret_headers`):**
     - Remote MCP OAuth servers (e.g., Atlassian) remain native per-harness passthrough (`auth = "oauth"`), letting Claude Code, Codex, and Antigravity use their built-in OAuth flows directly.
     - Because Antigravity's standalone `mcp_config.json` lacks `headersHelper`, lacks OS `${VAR}` expansion, and writes `.bak` copies of `mcp_config.json` on edits, **any HTTP server requiring `secret_headers` is skipped on Antigravity in v0.1 with an explicit status/preview notice** (`Skipped on Antigravity in v0.1: standalone mcp_config.json has no dynamic headersHelper; skipped to avoid writing plaintext secrets to disk/.bak`). STDIO servers with `secret_env` (`agenthub run-mcp <id> --data-dir <canonical_data_dir>`) and native `auth = "oauth"` HTTP servers work across all three harnesses in v0.1.
   - **v0.2 (Centralized Login-Once OAuth 2.0 + `agenthub bridge-http <id>`):**
     - Adds centralized OAuth 2.0 login once in AgentHub via **`agenthub auth login <id>`** and a Web Dashboard **Login** button (OAuth 2.0 Authorization Code + **PKCE** with **DCR / CIMD**), storing `access_token`, `refresh_token`, and `expires_at` in `<data_dir>/secrets.json`.
     - `agenthub mcp-headers <id> --data-dir <canonical_data_dir>` performs file-locked (`process.lock`) token auto-refresh for Claude Code and Codex, while **`agenthub bridge-http <id>`** provides a STDIO-to-HTTP proxy for Antigravity (unlocking both centralized OAuth and `secret_headers` HTTP servers on Antigravity with zero tokens in `mcp_config.json`).
     - Preserves **`auth = "harness-oauth"`** fallback for MCP vendors that strictly allowlist specific harness client IDs or redirect URIs.

### 4.3 Secrets in `args` / `url` & Universal Structural Redaction

Secrets in real configs often hide outside `env` and `headers` (for example `--api-key sk-...`, `postgresql://user:pass@host/db`, `https://user:token@host/mcp`, or `https://host/mcp?api_key=...`).
- **Default-Redact-All Output Filter (`hub-core::redact`):**
  - Applied unconditionally to **all** CLI diffs (`sync --dry-run`), `status`, `doctor`, `adopt` previews, and **all** `/api/v1/*` JSON responses, covering **both managed and unmanaged** entries:
    1. Every `env` map value -> `"<REDACTED>"`
    2. Every `headers` / `http_headers` map value -> `"<REDACTED>"`
    3. Every URL `userinfo` (`scheme://user:<REDACTED>@host`) and every URL query parameter value (`?param=<REDACTED>`)
    4. Database/URI connection-string passwords (`postgres://`, `mysql://`, `redis://`, `mongodb://`) -> `<REDACTED>`
    5. CLI `args` following secret flag patterns (`--*key*`, `--*token*`, `--*secret*`, `--*pass*`, `--auth*`, `-H`, `--header`, including `=value` forms) or matching known token prefixes (`sk-`, `ghp_`, `github_pat_`, `xoxb-`, `lin_api_`, `Bearer `, high-entropy hex/base64 >= 24 chars) -> `"<REDACTED>"`.
- **`adopt` Inline Secret Handling:**
  - When `adopt` discovers a server whose secret is embedded inside a `url` (userinfo or query string) or unextractable CLI `args`, it **does not copy that server into git-trackable `mcp.toml`**. Instead, it leaves the entry **unmanaged** on disk and emits an actionable warning showing how to switch to `secret_env` or `secret_headers`.

---

## 5. Skills Architecture: Orthogonal Policies, External Mounts & Windows Cascade

### 5.1 Two Orthogonal Skill Policies (`manual_only` vs. `hide_from_menu`)

`[Verified Fact]` Antigravity's `disable-slash-command: true` hides a skill from `/` autocomplete **while keeping autonomous model invocation enabled** (`https://antigravity.google/docs/skills.md`). Mapping `manual_only` to `disable-slash-command` was therefore incorrect. `hub.toml` models two separate boolean policies per skill:

| Policy in `hub.toml` | Intended Behavior | Claude Code (`SKILL.md`) | OpenAI Codex (`agents/openai.yaml`) | Google Antigravity (`SKILL.md`) |
| :--- | :--- | :--- | :--- | :--- |
| **`manual_only = true`** | Disable automatic model triggering; run **only** when explicitly invoked by the user. | `disable-model-invocation: true` | `policy.allow_implicit_invocation: false` | **Unsupported** (emits lossiness warning: *"Antigravity always allows autonomous model use on enabled skills; exclude Antigravity if auto-trigger is unsafe"*). |
| **`hide_from_menu = true`** | Hide from the interactive `/` slash-command picker while keeping background/model access. | `user-invocable: false` | **Unsupported** (emits lossiness warning: *"Codex continues listing enabled skills in `/` selector"*). | `disable-slash-command: true` |

### 5.2 External Skill Mounts Policy Behavior (Read-Only Direct Links in v0.1)

External skill mounts (`[[skills.external_sources]]`, e.g. `~/.local/share/dev-kit/skills`) belong to third-party updaters and **remain strictly read-only**:
- **Per-harness targeting without touching external files:** `agenthub` links target harness skill folders directly to `<external_mount>/<skill>` (`0` files written inside the external folder) and enforces per-harness exclusions via omitted links, Antigravity `skills.json` `exclude`, or Codex `[[skills.config]] enabled = false`.
- **Policy overrides (`manual_only` or `hide_from_menu`) on external mounts in v0.1:** Synthesizing derived wrapper directories (`<data_dir>/materialized-skills/`) is **deferred to v0.2** per the accepted v0.1 simplification scope. In v0.1, if `manual_only` or `hide_from_menu` is set on an external mount skill, `agenthub` never edits the external files and instead surfaces an explicit **lossiness notice** in `sync` preview, `status`, and `agenthub ui` (*"External mount is linked read-only in v0.1; frontmatter/YAML policy overrides are not written into external directories — exclude harnesses where auto-trigger is unsafe or copy the skill into `skills/`"*).

### 5.3 Cross-OS Skill Link Cascade, Case-Insensitivity & `skills.json` Ownership

1. **Three-tier link cascade:** Tier 1 POSIX `symlink` / Windows unprivileged `symlink_dir` -> Tier 2 Windows NTFS directory `junction` on `os error 1314` (unlinked via `RemoveDirectoryW` on the reparse point, never recursive delete!) -> Tier 3 hash-tracked `managed_copy` fallback (used on non-NTFS filesystems or if Spike A finds any Antigravity surface skips symlinked child folders).
2. **Case-insensitive collision check:** Because macOS APFS (default) and Windows NTFS are case-insensitive while Linux ext4 is case-sensitive, `hub-core` rejects case-colliding skill names or server keys (`Sql-Review` vs `sql-review`) across all platforms.
3. **`~/.gemini/config/skills.json` ownership boundary:** During skill *directory* discovery, `AntigravityAdapter` ignores loose metadata files (`skills.json`, `.migrated`) so they are never misclassified as skills. During `plan_skills`, `AntigravityAdapter` key-merges only hub-managed exclusion names (`tracked_antigravity_excludes` in `state.json`) into `skills.json`'s `"exclude"` array (used when a skill is enabled on Codex via `~/.agents/skills/` but disabled on Antigravity), preserving all user-authored `entries`, `include_only`, and unmanaged `exclude` values.

---

## 6. Adapter Contract, Version Gating & Coexistence Safety Model

### 6.1 Version Gating & Unknown File-Shape Refusal

Every `HarnessAdapter` inspects the installed harness version (`claude --version`, `codex --version`, `agy --version` / app bundle plist, cached by binary `mtime`) and enforces two guardrails:
1. **Minimum-version field gating:** Version-dependent keys (e.g., Codex `http_headers_helper` / `http_headers_helper_env_vars`, Antigravity `~/.agents/skills/` discovery `1.5.16+` and strict JSON `1.5.32+`) are gated against `AdapterCapabilities::min_versions`. If an older CLI is detected, `doctor` and `sync` emit an explicit version warning rather than writing unrecognized fields.
2. **Unknown file-shape refusal:** Before patching any target config file, the adapter validates its root structural shape (e.g. `~/.claude.json` root is a JSON object and `mcpServers`, if present, is a JSON object; `~/.codex/config.toml` `[mcp_servers]` is a TOML table; `mcp_config.json` contains only recognized root keys). If a future vendor update introduces a breaking root schema, `agenthub` fails closed (`Error::UnsupportedTargetShape`) and touches nothing.
3. **Codex profile awareness:** `CodexAdapter` patches top-level `[mcp_servers.<id>]` in `$CODEX_HOME/config.toml`, preserves `[profiles.*]` tables untouched, and scans `$CODEX_HOME/*.config.toml` profile files in read-only mode during `doctor` / `status` to warn if a named profile shadows a managed server.

### 6.2 Mode/ACL/Xattr-Preserving CAS Writes & App-Mutable Subfields

1. **Preserving `0600` modes, ACLs, and xattrs on atomic write:**
   - Creating a default temp file and calling `rename()` would reset `0600` `~/.claude.json`, `mcp_config.json`, or `<data_dir>/secrets.json` to umask `0644`!
   - **Unix (macOS/Linux), ordinary writes:** Sibling temp files `.agenthub-tmp-<pid>-<rand>` in the `realpath()` parent directory are opened with `mode(0o600)` from birth, then inherit the exact `st_mode` permissions (or `0600` for newly created MCP configs and `secrets.json`) and extended attributes (`xattr`) of the existing target file before `fsync()` + `rename()`.
   - **Windows (Beta), ordinary writes:** Uses `ReplaceFileW` (`REPLACEFILE_IGNORE_MERGE_ERRORS`) or Current-User-SID DACL creation on new `DataDir` files, preserving the destination file's Windows DACL/security descriptor and attributes atomically.
   - **Plaintext exception to permission preservation.** For either confirmed operation in §6.4, restrict the target and sibling temp file to `0600` on Unix or a Current-User-SID DACL on Windows **before writing any plaintext**. Tighten an existing `0644` target first. Verify effective access, prevent broad ACL inheritance or restoration on replacement, and fail closed if restrictions cannot be enforced.
   - Stale `.agenthub-tmp-*` files from crashed processes (dead PID or `> 1h` old) are swept during `sync` and `doctor`.
2. **Semantic JSON & CST TOML Preservation:**
   - TOML edits (`~/.codex/config.toml`) use `toml_edit` CST mutations, preserving comments and formatting outside managed `[mcp_servers.<id>]` tables.
   - JSON edits (`~/.claude.json`, `mcp_config.json`) preserve 100% of unmanaged keys/values, key insertion order (`preserve_order` / `jsonc-parser` CST), and detected indentation width (emitting strict comment-free RFC 8259 JSON for `mcp_config.json`).
3. **Post-Apply Verification, App Overwrites & App-Mutable Subfields:**
   - Immediately before `rename`/`ReplaceFileW`, `CasFileWriter` re-hashes the target file and retries patch computation up to 3 times if a running harness modified sibling keys mid-flight, followed by an **immediate post-apply verification read** confirming all expected managed keys exist on disk.
   - If a running harness later flushes a stale in-memory copy on exit and erases a key recorded in `state.json`, `agenthub status` classifies it specifically as `REMOVED_BY_HARNESS_APP` (*"Target harness likely overwrote config from memory; re-run `agenthub sync` after closing or reloading"*).
   - **App-mutable subfields excluded from drift hash:** Harnesses mutate runtime toggle fields inside server entries (`"disabled"` in Antigravity `mcp_config.json`; `"enabled"` observed on Codex `[mcp_servers.<id>]` toggles, to confirm across all Codex surfaces during PR 4 / Spike B). Each adapter declares `app_mutable_subfields()`, preserving the live on-disk value across syncs and excluding those subfields from canonical ownership hashes so toggling a server in `/mcp` never triggers false drift alerts!
4. **Post-Sync Restart Notices:**
   - Every `SyncResult` returns per-harness `ReloadRequirement` metadata displayed in both CLI output and `agenthub ui`:
     - **Claude Code:** MCP changes require restarting the Claude session or reconnecting via `/mcp` (skills live-reload).
     - **OpenAI Codex:** MCP changes require restarting Codex CLI / Desktop session (skills live-reload).
     - **Google Antigravity:** Updated MCP servers require clicking **Restart** in the `/mcp` panel (skills reload automatically per turn).

### 6.3 Exact Plugin Endpoint Matching (Including `run-mcp` Wrapping Case)

`hub-core` implements vendor-accurate plugin matching:
- **HTTP Endpoint Identity (matching Claude `mcp.md` rules):** Normalizes only scheme/host ASCII case, scheme default port (`:443` for `https`, `:80` for `http`), and trailing slash. **Preserves path, query string, userinfo, and non-default ports** because any difference there defines a distinct server in Claude Code!
- **STDIO Endpoint Identity:** Compares both the logical unwrapped `(command, args)` (normalizing `npx`/`uvx` package specifiers) **and** the actual emitted `(emitted_command, emitted_args)`.
- **Unified Safe Default Across All 3 Harnesses:**
  - Whenever an enabled plugin on harness `H` serves the same logical endpoint:
    - On **Codex and Antigravity** (which never deduplicate plugins), emitting a user entry spawns a duplicate server -> **exclude harness `H` by default** with a `COVERED_BY_PLUGIN` notice.
    - On **Claude Code**, if the server uses `run-mcp` wrapping (or differs in emitted command/URL), Claude's endpoint matcher sees `agenthub run-mcp <id> --data-dir <canonical_data_dir>` != plugin command and **spawns both**! Therefore, `agenthub` **also excludes Claude by default** whenever an enabled Claude plugin covers the endpoint (allowing explicit opt-in override only for unwrapped entries that match Claude's exact dedupe key).

### 6.4 Store-Reference Rollback Journals, `.bak` Audits & `agenthub eject`

1. **Secret-Free Store-Reference Journals (`<data_dir>/backups/<tx_id>.journal.json`, `0600`):**
   - No raw secret bytes or custom AES-GCM blobs are stored in journals.
   - During `adopt` or `collision = takeover` on an entry containing plaintext `env`/`headers` secrets, `agenthub` **moves the secret value into `<data_dir>/secrets.json` first** under `secret://backup/<tx_id>/<harness>/<server>/<key>` (plus `secret://<server>/<key>` for adopted active servers) and writes only the `SecretUri` reference into the rollback journal.
   - **Headless Linux/WSL support & fail-closed permission guard:** Because `<data_dir>/secrets.json` requires no GUI session or D-Bus Secret Service daemon, `adopt` and `collision = takeover` work seamlessly on headless Linux, SSH, and WSL workstations as well as macOS and Windows. If `0600` POSIX permissions or Current-User-SID Windows DACLs cannot be enforced on `<data_dir>` / `<data_dir>/secrets.json` (e.g., on a filesystem mount that ignores permissions), `agenthub` **fails closed** and refuses to extract or overwrite existing plaintext secrets so no insecure write or unrecoverable secret loss can occur.
   - **Journal retention & `secrets.json` backup pruning:** `agenthub` retains the most recent `20` rollback journals (or `30` days). Whenever old `<tx_id>.journal.json` files are pruned (automatically on `sync` or via `agenthub rollback --prune`), `hub-secrets` deletes every `secret://backup/<tx_id>/...` entry referenced by that journal from `<data_dir>/secrets.json` so orphaned backup credentials never accumulate.
   - `agenthub rollback` of a plaintext takeover defaults to restoring placeholders. Only an explicit user choice to re-materialize may restore plaintext from `secret://backup/<tx_id>/...` in `<data_dir>/secrets.json`. This and confirmed plaintext eject are the only exceptions to the normal harness-write rule. Both require §6.2 permissions and a warning that later harness backups can contain the values.
2. **Secret Store Health & All-Harness Backup Scanner (`agenthub doctor`):**
   - Verify the `0700` data directory, `0600` store or Current-User-SID DACL, JSON schema, and every active and journal `secret://` key (including `secret://backup/...`). Diagnose missing or malformed `secrets.json`, invalid permissions and missing keys separately. Emit an explicit unresolved-variable diagnostic for each unset or empty `env://<VAR>` without revealing values.
   - Scans both verified and workstation-observed backup/recovery patterns across **all three** harnesses:
     - Claude: `~/.claude.json.backup` (Claude-created), plus observed `~/.claude.json.bak*` and `~/.claude/backups/*`
     - Codex: `$CODEX_HOME/config.toml.bak*`, `$CODEX_HOME/*.bak*`
     - Antigravity: `~/.gemini/config/mcp_config.json.bak*`, `~/.gemini/antigravity/*.bak*`, plus observed `~/.gemini/config/*.recovery`
   - Reports world/group-readable modes and presence of secret-shaped key names (never printing values), and **explicitly advises rotating any API keys/tokens that ever existed in plaintext on disk**.
3. **Clean Uninstall / Detach (`agenthub eject [<server> | --all]`):**
   - Rewrites managed entries in `~/.claude.json`, `~/.codex/config.toml`, and `~/.gemini/config/mcp_config.json` from `run-mcp` / `mcp-headers` wrappers back into native direct `command`/`args`/`url` entries and removes ownership from `state.json` (optionally converting skill symlinks into standalone directory copies with `--copy-skills`).
   - Requires explicit user choice for secret-bearing servers:
     - `--secrets env-placeholders` *(default)*: emits `"${VAR}"` on Claude Code and `env_vars = ["VAR"]` / `env_http_headers` on Codex, and on Antigravity either omits the secret `env` entry on STDIO servers (when `--antigravity-inherit-env` is selected so the server inherits `VAR` from Antigravity's process environment) or writes the unified placeholder `"<SET_IN_MCP_CONFIG>"` (zero plaintext written). Both CLI and UI explicitly remind the user that **`"${VAR}"`, `env_vars`, and inherited env vars work only when `VAR` is present in the harness process environment** (macOS/Windows GUI app launches do not load interactive `.zshrc`/`.bashrc` exports unless configured in the OS user environment or launched from that terminal).
     - `--secrets omit`: removes secret-bearing servers from target files cleanly.
     - `--secrets materialize-plaintext` requires explicit confirmation. Materialize only `secret://` values from `<data_dir>/secrets.json` into restricted harness files under §6.2. Keep `env://` bindings as native environment references or explicit inheritance. Refuse unsupported bindings instead of writing ambient shell values.

---

## 7. Future Memory Architecture & Open Questions (Design Only, Post-v0.1)

The leading post-v0.1 candidate remains a built-in STDIO MCP server (`agenthub serve-mcp memory`) backed by local SQLite in `WAL` mode (`<data_dir>/memory.db`), paired in v0.2 with a small fenced instruction block for pinned standing rules. Before implementing memory in v0.2+, three open architectural questions must be resolved empirically:

1. **Workspace Scoping & Per-Harness MCP `roots` Support:** A globally configured STDIO MCP server does not automatically know which repository a user is working in unless the harness sends MCP `roots/list` (or spawns global STDIO servers with `cwd` set to the active workspace). We must test `roots/list` and `cwd` behavior across Claude Code, Codex (CLI + Desktop), and Antigravity (CLI + App + IDE) to decide between automatic `roots`-based scoping vs. explicit `workspace` tool parameters.
2. **Overlap with Native Harness Memory Systems:** Claude Code (`CLAUDE.md` + project auto-memory), Codex (`AGENTS.md` + task/dot memory), and Antigravity (`GEMINI.md` + conversation knowledge) each ship native memory layers. Shared MCP memory must focus on **cross-harness episodic & architectural recall** without fighting or duplicating native per-turn prompt files.
3. **Git Worktrees & Multi-Branch Isolation:** Determine whether repo-scoped memories key off `git rev-parse --git-common-dir` (shared across sibling worktrees of one repo) with optional branch annotations so parallel agent worktrees share repo facts safely.

v0.1 reserves only the optional `[memory]` table in `hub.toml` (preserved by `toml_edit`) and the `memory` / `serve-mcp` CLI subcommand names.

---

## 8. v0.1 Distribution & Code-Signing Architecture

### 8.1 Lean v0.1 Install Channels (`https://github.com/risyadul/agenthub`)

Per the locked v0.1 release scope, v0.1 ships high-leverage, low-maintenance binary channels from `https://github.com/risyadul/agenthub` (**no `crates.io` publishing in v0.1**; `crates.io`, `WinGet`, `Scoop`, `AUR`, `.deb`/`.rpm`, `npm`, and `homebrew-core` wait for v0.2+):

| Platform | v0.1 Status | Install Channels Shipped in v0.1 | Binary Path Written Into Harness Configs |
| :--- | :--- | :--- | :--- |
| **macOS** (`arm64`, `x86_64`) | **Supported** | Project **Homebrew Tap** (`brew install risyadul/tap/agenthub`) + `install.sh` (`cargo-dist`) | Stable symlink `/opt/homebrew/bin/agenthub` or `~/.local/bin/agenthub` (never versioned Cellar paths). |
| **Linux** (`x86_64`, `arm64`) | **Supported** | Static `musl` archive via `install.sh` (`cargo-dist`) + Homebrew on Linux | `~/.local/bin/agenthub` or `/home/linuxbrew/.linuxbrew/bin/agenthub`. |
| **Windows** (`x86_64`, `arm64`) | **Beta** | `install.ps1` + standalone `.zip` on GitHub Releases (`cargo-dist`) | `%LOCALAPPDATA%\Programs\agenthub\agenthub.exe` (or `scoop\apps\agenthub\current\agenthub.exe` junction later in v0.2, avoiding extra `.shim` wrapper hops). |

*(Note: `cargo-dist` natively generates `install.sh`, `install.ps1`, GitHub Release archives, `SHA256SUMS`, and Homebrew tap formulas; it does not support Scoop publishing and WinGet support remains unimplemented upstream, which aligns cleanly with deferring Scoop/WinGet to v0.2.)*

### 8.2 Locked v0.1 Signing Decision: Unsigned (`$0`) + Attestations (Signing Optional Post-v0.1)

- **Why v0.1 ships unsigned (`$0`) without macOS Keychain friction:**
  - When an application uses macOS Login Keychain (`Security.framework`), ad-hoc code signatures (`codesign -s -`) change their Code Directory Hash (`CDHash`) on every binary update and trigger repeated Keychain authorization prompts. Replacing OS Keychain in v0.1 with `<data_dir>/secrets.json` (`0600`) completely eliminates macOS Keychain `CDHash` ACL reprompts across upgrades.
  - Consequently, **Apple Developer ID signing is not required for v0.1**: all six v0.1 release archives ship unsigned (`$0`, using standard linker ad-hoc signing on `aarch64-apple-darwin`) paired with **`SHA256SUMS`** and **GitHub Artifact Attestations (`gh attestation verify`)**.
- **Honest Gatekeeper & SmartScreen UX Trade-Off in v0.1:**
  - **macOS:** On standard unmanaged installations, `brew install risyadul/tap/agenthub` and `install.sh` typically avoid browser quarantine and the binary is expected to run immediately. Local MDM or endpoint policy can still block execution. Browser downloads may carry `com.apple.quarantine` and trigger Gatekeeper checks on unsigned archives. Verify `SHA256SUMS` and run `gh attestation verify <archive> --repo risyadul/agenthub` before installation.
  - **Windows (Beta):** Unsigned `.zip` / `install.ps1` binaries may display a Windows Defender SmartScreen unknown-publisher prompt during the Beta period.
  - **Linux:** Verified via `SHA256SUMS` in `install.sh` and `gh attestation verify --repo risyadul/agenthub`.
- **Optional Post-v0.1 Code-Signing Hooks:**
  - `.github/workflows/release.yml` includes secret-gated optional steps so code signing can be enabled post-v0.1 without reworking release automation:
    - **macOS (Post-v0.1 option):** Apple Developer ID Application ($99/yr) + `notarytool` notarization (required for seamless browser-downloaded binaries and recommended before introducing optional `keychain://` support in v0.2+).
    - **Windows (Post-v0.1 options):** **SignPath Foundation** (free OSS code-signing program integrated with GitHub Actions for qualifying open-source repositories — best zero-cost global option), standard commercial OV/EV certificates, or Azure Artifact Signing (~$10/mo, noting Microsoft restricts individual Public Trust validation to developers physically located in the US or Canada).
