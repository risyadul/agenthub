# Open-Source Strategy, Governance & Repository Guide (`docs/plan/open-source.md`)

**Status:** Final v0.1 Open-Source Policy (Owner Decisions Locked — Item 122, 2026-12-20)
**Project & Public Repository:** **AgentHub** (`agenthub`) · `https://github.com/risyadul/agenthub`

This document defines the dual-license structure and trademark policy, monorepo layout (with crate-local embedded React + shadcn/ui Relay dashboard assets and anonymized research/fixtures), contributor workflow, lightweight governance, local threat-model security policy (including the `0600` `<data_dir>/secrets.json` trade-off), and zero-telemetry guarantee.

---

## 1. License Decision: Dual `MIT OR Apache-2.0` + Separate Trademark Policy

### 1.1 Owner Decision: Dual `MIT OR Apache-2.0`

Per owner decision (2026-12-18), the repository and all workspace crates (`hub-core`, `hub-secrets`, `hub-adapters`, `hub-server`, `hub-cli`) use the Rust ecosystem standard **dual `MIT OR Apache-2.0` license** (`LICENSE-MIT` + `LICENSE-APACHE` at the repository root, `license = "MIT OR Apache-2.0"` in `Cargo.toml`):

- **Why Dual `MIT OR Apache-2.0` fits best:**
  1. **Zero downstream ecosystem friction:** Matches the Rust standard library, `tokio`, `serde`, `axum`, `clap`, and `toml_edit`. External tools or IDE integrations that require MIT compatibility can link `hub-core` or `hub-adapters` under MIT, while enterprise users who prefer Apache-2.0's explicit terms can elect Apache-2.0.
  2. **Inbound contributor patent grant:** Following standard Rust convention, `CONTRIBUTING.md` and `LICENSE-APACHE` state that unless a contributor explicitly specifies otherwise, any contribution intentionally submitted for inclusion is dual-licensed under both MIT and Apache-2.0, securing Apache-2.0 Section 3's express patent grant from every contributor.
  3. **Avoids copyleft adoption barriers:** Unlike `dhvcc/code-agnostic` (GPL-3.0), permissive licensing allows engineers to install `agenthub run-mcp` on corporate workstations without legal blockers.

### 1.2 Accurate Trademark Statement (`TRADEMARK.md`)

- **Important legal distinction:** Apache-2.0 Section 6 **does not create or enforce trademark protection**; it merely *withholds* a trademark license (*"This License does not grant permission to use the trade names, trademarks, service marks, or product names of the Licensor..."*). Under both MIT and Apache-2.0, actual protection against confusingly named third-party forks or modified binary redistributions comes from **applicable trademark law** paired with a clear **`TRADEMARK.md` policy**.
- **What `TRADEMARK.md` states (modeled on standard Rust/Mozilla/Linux Foundation OSS policies):**
  - Anyone may fork, modify, and redistribute the source code under `MIT OR Apache-2.0`.
  - Unmodified builds of official tagged releases (for example, Linux distribution packages) may use the **AgentHub** / `agenthub` name to truthfully describe the software.
  - Modified forks or third-party commercial binaries **must use a distinct name and binary identifier** so users are never misled into running an unverified binary that accesses their local secret store (`<data_dir>/secrets.json`) or harness configurations under the official **AgentHub** / `agenthub` name.

---

## 2. Target Repository Layout (`https://github.com/risyadul/agenthub`)

```text
agenthub/
├── Cargo.toml                     # Rust workspace root (license = "MIT OR Apache-2.0")
├── Cargo.lock                     # Committed for reproducible CLI & server builds
├── rust-toolchain.toml            # Pinned stable Rust toolchain + clippy/rustfmt
├── dist-workspace.toml            # cargo-dist config (unsigned v0.1 + attestations, install.sh, Windows Beta install.ps1, Homebrew tap)
├── LICENSE-APACHE                 # Apache License 2.0 full text
├── LICENSE-MIT                    # MIT License full text
├── TRADEMARK.md                   # Concise OSS trademark usage policy for forks/redistributors
├── README.md                      # Quickstart, macOS/Linux + Windows Beta install, Relay UI screenshots
├── CONTRIBUTING.md                # Dev setup + 4-step "Add a Harness Adapter" guide
├── SECURITY.md                    # Vulnerability reporting + explicit local/loopback & 0600 secrets.json threat model
├── CODE_OF_CONDUCT.md             # Contributor Covenant v2.1
├── crates/
│   ├── hub-core/                  # Schema, mode-preserving CAS writer (.agenthub-tmp-*), universal redactor, sync/adopt/eject
│   ├── hub-secrets/               # Local 0600 <data_dir>/secrets.json (secret://) + env:// (keychain://, vault.age & op:// in v0.2+)
│   ├── hub-adapters/              # HarnessAdapter trait + claude, codex, antigravity (+ template_adapter.rs.example)
│   │   └── tests/fixtures/        # 100% synthetic golden fixtures (zero personal paths or real tool names)
│   ├── hub-server/                # 127.0.0.1 axum API (/api/v1/*), default-browser 0600 bootstrap, Bearer auth, auto-shutdown
│   │   ├── build.rs               # Enforces ui-dist/index.html on release builds; stub fallback for cargo test
│   │   └── ui-dist/               # Crate-local Vite build output embedded via rust-embed (no crates.io publish in v0.1)
│   └── hub-cli/                   # agenthub binary entrypoint (init, sync, status, adopt, eject, doctor, secret, rollback, ui, run-mcp, mcp-headers)
├── ui/                            # Embedded Relay Dashboard Source (React 19 + shadcn/ui on Base UI + Tailwind CSS v4 + Vite)
│   ├── .npmrc                     # save-exact=true for pinned supply-chain reproducibility
│   ├── pnpm-workspace.yaml        # minimumReleaseAge: 10080 (7-day release-age guard, zero unapproved exemptions)
│   ├── package.json               # Lean pinned runtime deps (@base-ui/react, react, cn, cva, lucide-react + offline Fontsource fonts)
│   ├── pnpm-lock.yaml             # Enforced via --frozen-lockfile in CI
│   ├── components.json            # Generated via `shadcn init --base base`
│   ├── vite.config.ts             # Outputs directly to ../crates/hub-server/ui-dist
│   ├── src/
│   │   ├── api/generated.ts       # Auto-generated from Rust DTOs via ts-rs
│   │   ├── components/ui/         # shadcn/ui Base UI primitives
│   │   └── views/                 # Approved Relay 6-screen flow: Overview, Add MCP, Skills, Sync Review, Import, Eject Dialog
│   └── e2e/                       # Headless Playwright + @axe-core/playwright E2E & leak-audit tests
├── docs/
│   ├── plan/                      # Product plan, architecture, MVP tasks, naming, open-source policy
│   ├── mockups/directions/        # Approved Relay 6-screen mockup and 62 neutral-icon previews
│   ├── research/                  # Anonymized harness schema & reference project audits (zero personal tool names)
│   └── adapters/                  # Spikes A & B reports and per-harness schema guides
└── .github/
    ├── ISSUE_TEMPLATE/
    │   ├── bug_report.yml
    │   ├── new_harness_adapter.yml
    │   └── feature_request.yml
    └── workflows/
        ├── ci.yml                         # macOS + Linux + Windows Beta + Playwright + gitleaks + pnpm audit
        ├── nightly-harness-contract.yml   # Runs claude and codex against generated configs, plus agy if verified headless in CI
        └── release.yml                    # Reproducible UI + 6-target unsigned v0.1 Rust builds, SHA256SUMS, attestations, Homebrew tap (+ optional post-v0.1 signing hooks)
```

---

## 3. `CONTRIBUTING.md` & Public Hygiene Rules

1. **Fast Local Setup (Rust-Only vs. Full UI):**
   - Because `crates/hub-server/build.rs` generates a tiny debug fallback when `ui-dist/` is absent, **Rust adapter contributors do not even need Node/pnpm installed** to run `cargo test --workspace`!
   - Full UI + E2E contributors use Rust stable + Node `22+` + `pnpm`: `pnpm --dir ui install --frozen-lockfile && pnpm --dir ui build && cargo test --workspace`.
2. **4-Step External Adapter Contribution Guide (Cursor, Gemini CLI, OpenCode, etc.):**
   - Cite official vendor documentation URLs in the PR description for config paths, transport schemas, skill symlink behavior, app-mutable subfields, and plugin deduplication rules.
   - Implement `HarnessAdapter` in `crates/hub-adapters/src/<harness>.rs` from `template_adapter.rs.example` (including `is_app_managed_mcp`, `app_mutable_subfields`, version gating, and unknown file-shape refusal).
   - Add synthetic golden fixtures (`existing`, `expected_after_sync`, `expected_after_eject`, `expected_after_rollback`).
   - Add the new CLI's read-only config parser command (when publicly installable) to `.github/workflows/nightly-harness-contract.yml`.
3. **Public Repository Hygiene Gates (Enforced in CI):**
   - **Zero personal workstation data & neutral brand icons:** Test fixtures, research notes (`docs/research/`), and UI mockups must use neutral open-source developer examples (`github`, `linear`, `sentry`, `postgres-local`, `playwright`), and any real third-party vendor brand logos used in local design exploration (`docs/mockups/directions/`) must be replaced with neutral non-trademarked icons/monograms before public release on GitHub (`ui/` ships zero vendor trademark SVGs). CI runs `gitleaks` plus a banned-pattern check so personal paths, usernames, or private company tool names never enter git history.
   - **Frontend dependency & release-age discipline:** `pnpm-workspace.yaml` enforces a 7-day minimum release age (`minimumReleaseAge: 10080`) with zero `minimumReleaseAgeExclude` exemptions allowed without explicit maintainer security sign-off. Any PR modifying `ui/package.json` or `pnpm-workspace.yaml` requires maintainer review explaining why the dependency is needed on a security-sensitive localhost surface.
   - **Isolated test homes only:** Every test must use `HostEnv::isolated(temp_dir)` and never read or write the developer's real `$HOME` / `%USERPROFILE%`.

---

## 4. Lightweight Governance (`GOVERNANCE-LIGHT`)

- **Core Maintainer (Project Owner):** Owns roadmap, release signing, `hub-core`, `hub-secrets`, `hub-server`, and `ui/` dependency approvals.
- **Scoped Adapter Codeowners (`.github/CODEOWNERS`):** Contributors who add and maintain a community harness adapter (e.g., `cursor.rs`, `opencode.rs`) can be invited as scoped reviewers for that adapter file and its fixtures without holding merge access to `hub-secrets` or release workflows.
- **72-Hour Schema RFC Window:** Any change to `hub.toml` / `mcp.toml` keys or `SecretUri` syntax is posted as a short RFC issue for at least 72 hours before merge.

---

## 5. Security Policy (`SECURITY.md`)

- **Private Reporting:** Enable **GitHub Private Vulnerability Reporting** (`Security -> Report a vulnerability`) from day one (48-hour acknowledgement target, 45-day coordinated disclosure).
- **Explicit In-Scope Threat Model:**
  1. **Cross-Origin Browser & DNS-Rebinding Attacks against `127.0.0.1`:** Any bypass of the `Host` allowlist, `Origin` / `Sec-Fetch-Site` enforcement, or `Authorization: Bearer` header requirement.
  2. **Sibling Localhost Port / Container Loopback Exposure:** Any cookie usage (forbidden due to RFC 6265 port-sharing) or failure to require the Bearer session token against local containers or processes on other localhost ports.
  3. **Multi-User OS Credential & `argv` Exposure:** Any leak of UI bootstrap tokens into browser-opener `argv` (`/proc/<pid>/cmdline`, mitigated by launching the OS default `http` browser directly against a `0600` local HTML bootstrap file) or any world/group-readable creation window on `<data_dir>/secrets.json`, `<data_dir>/applied-mcp.json`, rollback journals, or `.agenthub-tmp-*` temp files (`0600` POSIX mode / Current-User-SID Windows DACL required from creation, with `hub-secrets` failing closed if `0600` / user-SID DACL cannot be enforced). (`secret_args` CLI templating is deferred out of v0.1 specifically to avoid placing credentials in `argv`.)
  4. **Secret Value Leakage in Git-Trackable Config, Logs, Diffs, or HTTP Responses:** Any persistence of secret bytes inside `ConfigDir` (`~/.config/agenthub/`), `applied-mcp.json`, or `backups/*.journal.json`, any bypass of `hub-core::redact` (covering managed and unmanaged `env`, `headers`, URL `userinfo`/query strings, DSN passwords, and secret CLI flags), or any serialization of `SecretValue` over `/api/v1/*`.
  5. **Symlink / NTFS Junction Traversal or Destructive Unlink:** Any directory traversal (`../`) in skill names or recursive deletion through an NTFS junction / POSIX symlink.
  6. **Shell Command-Injection in `headersHelper` / `http_headers_helper`:** Any unvalidated server ID (must match `^[a-zA-Z0-9_-]{1,64}$`) or unescaped executable path on macOS, Linux, or Windows (`cmd.exe` / PowerShell).
- **Local `0600` Secret Store Trade-Off & Explicit Out-of-Scope Boundary:**
  - **Local storage in v0.1.** `secret://` values live in `<data_dir>/secrets.json` under a `0700` directory with `0600` files on Unix or a Current-User-SID DACL on Windows. Any unsandboxed process running as that user can read the unlocked store. Optional `keychain://`, `vault.age` and `op://` providers are planned for v0.2+.
  - **Harness files and backups.** Ordinary `sync`, `adopt`, `status` and `ui` flows never add plaintext secrets to harness entries. Existing unmanaged credentials can remain in place. Only `agenthub eject --secrets materialize-plaintext` and `agenthub rollback` with explicitly selected re-materialization of a plaintext takeover may write plaintext after confirmation. Both must first enforce `0600` or a Current-User-SID DACL, retain `env://` as native references and warn that subsequent harness backups may contain credentials. Neither exception permits plaintext in Git-trackable config, AgentHub journals, CLI diffs or HTTP responses.
  - **Out-of-scope:** Code already running unsandboxed as the **same OS UID / Windows User SID** (which already holds direct OS permission to read `<data_dir>/secrets.json` and edit `~/.claude.json` / user executables), and vulnerabilities inside third-party MCP server binaries configured by the user.

---

## 6. Telemetry Stance: **Strictly Zero Telemetry (`None`)**

- **No telemetry code is compiled into either the Rust binary or the React frontend.**
- In v0.1, `agenthub` makes **zero outbound network requests** during `init`, `adopt`, `sync`, `status`, `eject`, `doctor`, `secret`, `rollback`, `run-mcp`, `mcp-headers`, or `ui` (in v0.2, opt-in `agenthub auth login` / OAuth refresh and `bridge-http` connect solely to user-configured MCP endpoints — never to any AgentHub or analytics endpoint).
- Update notifications are delegated entirely to package managers (`brew outdated`, GitHub Releases watch). Users can verify zero network egress at any time via OS firewalls, Little Snitch / LuLu, or `lsof -i`.
