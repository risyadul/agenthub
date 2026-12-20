# Open-Source Project Naming Study — Round 2 (`docs/plan/naming.md`)

**Status:** Final Owner Decision Recorded (`2026-12-20`) — Historical Round 2 Availability Study Preserved Below (`2026-12-18`)
**Methodology (Round 2 Study):** Strictly **read-only** queries against public HTTP APIs, RDAP servers, DNS resolvers, and public trademark/web indexes. Zero accounts, repositories, packages, or domains were registered or reserved.

---

## Final Owner Decision (2026-12-20)

On `2026-12-20` (Item 122), the project owner locked in the final naming and repository coordinates for v0.1:

- **Project Name:** **AgentHub**
- **CLI Binary:** `agenthub`
- **Public GitHub Repository:** `https://github.com/risyadul/agenthub`
- **Filesystem & Environment Conventions:**
  - **Config Dir:** `~/.config/agenthub/` (macOS/Linux), `%APPDATA%\agenthub\config\` (Windows)
  - **Data Dir:** `~/Library/Application Support/agenthub/` (macOS), `~/.local/share/agenthub/` (Linux), `%LOCALAPPDATA%\agenthub\` (Windows)
  - **Environment Variable:** `AGENTHUB_BROWSER`
  - **Atomic Temp Files:** `.agenthub-tmp-*`

> **Scope note:** `v0.1` distributes prebuilt binaries directly via GitHub Releases (`https://github.com/risyadul/agenthub`), `install.sh`, Windows Beta `install.ps1`, and `risyadul/homebrew-tap` (with **no** `crates.io`, `npm`, or `PyPI` package publishing in `v0.1`). No claims are made here regarding `agenthub` package-registry or domain availability. The Round 2 coined-name availability study from `2026-12-18` is retained intact below for historical reference.

---

## 1. Why Round 1 Picks Were Disqualified (Lessons Applied)

Independent review of Round 1 exposed two blind spots in our initial 5-result check, and our deeper Round 2 near-spelling check uncovered a third:

1. **`terret` (Disqualified — Direct Niche Collision):** Case-insensitive full-page GitHub search and RubyGems/domain checks showed `terret` is already used in our exact AI coding harness niche (`terret-org/terret` *"Ruby-native, model-agnostic agent harness"* at `terret.org`; `novectron/Terret` Windows app managing Claude Code, Codex, OpenCode, and Antigravity created 2026-12-17; `early-effect/terret` *"Coding hosts talk to coding harnesses"*; plus `terret` on RubyGems and `terret.com`).
2. **`harnctl` (Disqualified — Crowded Near-Spelling):** Sits directly next to four existing `harnessctl` repositories building adjacent agent/harness control tooling.
3. **`harnmux` (Retained Below as Baseline, Downgraded from Top 3 — Near-Spelling Collision Found in Round 2):** While the exact string `harnmux` remains `404` across every package registry and `.dev`/`.sh`/`.com`/`.org`, our Round 2 near-spelling search (`"harnessmux"`) uncovered **`HarnessMux`** (`github.com/harnessmux`, `localtaskrepo/harnessmux` *"Run coding-agent CLI sessions (Claude, Codex, Copilot, Gemini...)"*, `pypi.org/project/harnessmux/`, and `harnessmux.com`). Shipping `harnmux` alongside `harnessmux` in the same CLI ecosystem would invite constant user confusion.
4. **`hamekit` (Screened & Dropped — Trademark Phonetic Similarity):** Screened during Round 2 (`404` on all registries and all 4 TLDs), but rejected during trademark screening because `hamekit` differs by one letter from Apple's registered **`HomeKit`** mark in Class 9 software.

---

## 2. Round 2 Verification Protocol & Exact Queries (`2026-12-18`)

Every candidate in Section 3 was tested against **12 read-only checks** on `2026-12-18`:

1. **GitHub Account/Org:** `GET https://api.github.com/users/<name>` (`404` = available)
2. **GitHub Exact-Name Repos:** `GET https://api.github.com/search/repositories?q=<name>+in:name&per_page=50`
3. **GitHub Near-Spellings & Niche Lookalikes:** `GET https://api.github.com/search/repositories?q="<hyphen-or-expanded>"+OR+"<name>+agent"+OR+"<name>+mcp"&per_page=50` + web search for `"<name>"` and hyphenated/spaced variants alongside `agent`, `mcp`, `harness`, `cli`
4. **crates.io:** `GET https://crates.io/api/v1/crates/<name>` (`404` = available)
5. **npm:** `GET https://registry.npmjs.org/<name>` (`404` = available)
6. **PyPI:** `GET https://pypi.org/pypi/<name>/json` (`404` = available)
7. **RubyGems:** `GET https://rubygems.org/api/v1/gems/<name>.json` (`404` = available)
8. **Homebrew Formula & Cask:** `GET https://formulae.brew.sh/api/formula/<name>.json` & `.../cask/<name>.json` (`404` on both = available)
9. **`.dev` Domain:** `GET https://pubapi.registry.google/rdap/domain/<name>.dev` + `dig +short NS <name>.dev` (`404` + `NONE` = available)
10. **`.sh` Domain:** `GET https://rdap.identitydigital.services/rdap/domain/<name>.sh` + `dig +short NS <name>.sh` (`404` + `NONE` = available)
11. **`.com` Domain:** `GET https://rdap.verisign.com/com/v1/domain/<name>.com` + `dig +short NS <name>.com` (`404` + `NONE` = available)
12. **`.org` Domain & Public Trademark Screen:** `GET https://rdap.publicinterestregistry.org/rdap/domain/<name>.org` + `dig +short NS <name>.org`, plus read-only public web/trademark search across USPTO / EUIPO / WIPO references (`("<name>") (trademark OR USPTO OR EUIPO OR WIPO OR software)`). *(Note: Before filing a commercial trademark application, a formal clearance search via USPTO Trademark Search / EUIPO eSearch / WIPO Global Brand Database UI is still recommended.)*

---

## 3. Round 2 Master Availability Matrix (9 Candidates: 8 New + `harnmux` Baseline)

All 9 candidates below returned **HTTP `404` (Available)** on **crates.io, npm, PyPI, RubyGems, Homebrew Formula, and Homebrew Cask** on `2026-12-18`. The table highlights the differentiating columns (GitHub Org, Exact & Niche Lookalike Repos, all 4 TLDs, and Trademark/Web Screen):

| # | Candidate & Pronunciation | Meaning & Craft Metaphor | GitHub User/Org | GitHub `in:name` & Lookalikes | Registries (`crates`, `npm`, `pypi`, `gem`, `brew`) | `.dev` / `.sh` / `.com` / `.org` (RDAP + NS) | Public Trademark & Web Screen (2026-12-18) |
| :- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| 1 | **`tackloom`**<br>`/ˈtæk.luːm/` (*TAK-loom*) | **Tack** (equestrian collective noun for all harnesses, bridles, and reins) + **loom** (weaves one canonical set of tools/skills cleanly across every harness). | **Available** (`404`) | **`0` exact**, **`0` lookalike/niche** (`"tack-loom"`, `"tackloom agent/mcp"` = `0`) | **All 5 Available** (`404`) | **All 4 Available** (`.dev`, `.sh`, `.com`, `.org` all `404` / `no NS`) | **Clean:** `0` USPTO/EUIPO/WIPO or software hits. |
| 2 | **`reinmux`**<br>`/ˈreɪn.mʌks/` (*RAYN-muks*) | **Rein** (the control lines running through a harness) + **mux** (multiplexer, nodding to `tmux`): multiplexes one set of reins across coding agents. | **Available** (`404`) | **`0` exact**, **`0` lookalike/niche** (`"rein-mux"`, `"reinsmux"`, `"reinmux agent/mcp"` = `0`) | **All 5 Available** (`404`) | **All 4 Available** (`.dev`, `.sh`, `.com`, `.org` all `404` / `no NS`) | **Clean:** `0` USPTO/EUIPO/WIPO or software hits. |
| 3 | **`sleybox`**<br>`/ˈsleɪ.bɒks/` (*SLAY-boks*) | A **sley** is the weaver's reed on a loom that spaces warp threads evenly after the **loom harnesses** so threads never cross or snarl + **box**. | **Available** (`404`) | **`0` exact**, **`0` lookalike/niche** (`"sley-box"`, `"sleybox agent/mcp"` = `0`) | **All 5 Available** (`404`) | **All 4 Available** (`.dev`, `.sh`, `.com`, `.org` all `404` / `no NS`) | **Clean:** `0` USPTO/EUIPO/WIPO or software hits (only historical textile dictionary term *sley-box*). |
| 4 | **`yokemux`**<br>`/ˈjoʊk.mʌks/` (*YOHK-muks*) | **Yoke** (the crosspiece coupling multiple draft harnesses so two or more pull together in sync) + **mux**. | **Available** (`404`) | **`0` exact**, **`0` lookalike/niche** (`"yoke-mux"`, `"yokemux agent/mcp"` = `0`) | **All 5 Available** (`404`) | **All 4 Available** (`.dev`, `.sh`, `.com`, `.org` all `404` / `no NS`) | **Clean:** `0` USPTO/EUIPO/WIPO or software hits. |
| 5 | **`tackmux`**<br>`/ˈtæk.mʌks/` (*TAK-muks*) | **Tack** (all harness gear) + **mux** (multiplexer): short, punchy 7-letter CLI command (`tackmux ui`, `tackmux sync`). | **Available** (`404`) | **`0` exact**, **`0` lookalike/niche** (`"tack-mux"`, `"tackmux agent/mcp"` = `0`) | **All 5 Available** (`404`) | **All 4 Available** (`.dev`, `.sh`, `.com`, `.org` all `404` / `no NS`) | **Clean:** `0` USPTO/EUIPO/WIPO or software hits. |
| 6 | **`cinchmux`**<br>`/ˈsɪntʃ.mʌks/` (*SINCH-muks*) | **Cinch** (the strap that secures a harness/saddle snugly in place; also "a cinch" = effortless) + **mux**. | **Available** (`404`) | **`0` exact**, **`0` lookalike/niche** (`"cinch-mux"`, `"cinchmux agent/mcp"` = `0`) | **All 5 Available** (`404`) | **All 4 Available** (`.dev`, `.sh`, `.com`, `.org` all `404` / `no NS`) | **Clean:** `0` USPTO/EUIPO/WIPO or software hits. |
| 7 | **`fairmux`**<br>`/ˈfɛər.mʌks/` (*FAIR-muks*) | **Fairlead** (rigging guide ring keeping lines aligned and chafe-free) + **mux**. | **Available** (`404`) | **`0` exact** (`fairmux in:name` = `0`); 1 unrelated video tool `RucLinux/FairyMux` (0 stars) | **All 5 Available** (`404`) | **All 4 Available** (`.dev`, `.sh`, `.com`, `.org` all `404` / `no NS`) | **Clean** on `fairmux`; minor visual similarity to unrelated `FairyMux` repo. |
| 8 | **`hamebox`**<br>`/ˈheɪm.bɒks/` (*HAYM-boks*) | **Hames** are the twin curved bars on a draft harness collar where all trace lines attach + **box**. | **Available** (`404`) | **`0` exact**, **`0` GitHub lookalikes** (`"hame-box"`, `"hamebox agent/mcp"` = `0`) | **All 5 Available** (`404`) | **All 4 Available** (`.dev`, `.sh`, `.com`, `.org` all `404` / `no NS`) | No USPTO/EUIPO software filing found, **but** web search shows an existing eBay hardware seller/brand label "Hamebox" and a Minecraft server video. |
| 9 | **`harnmux`** *(Round 1 carry-over)*<br>`/ˈhɑːrn.mʌks/` (*HARN-muks*) | **Harness** + **mux**. | **Available** (`404`) | **`0` exact `harnmux`**, **BUT 2 direct niche lookalikes:** `harnessmux/.github` & `localtaskrepo/harnessmux` (AI coding-agent CLI runner) | `harnmux` `404` on all 5, **but `harnessmux` is taken on PyPI** | `harnmux.{dev,sh,com,org}` `404`, **but `harnessmux.com` is registered** | **Collision risk:** `HarnessMux` operates in the exact Claude/Codex/Gemini coding-CLI niche. |

*(Additional Round 2 candidates checked and filtered out due to `.com`/GitHub/registry occupancy: `checkrein` [`checkrein.com` + GH user taken], `browband` [`.com`/`.org` taken], `rigloom` [`.com`/`.org` taken], `reinkit` [`.com` taken], `padtree` [`.com` + GH user taken], `reinloom` [GH org + `.dev`/`.com` taken], `traceloom` [npm/PyPI/GH org/`.com` taken], `heddle` [crates/npm/PyPI/all 4 TLDs taken], `tracebar` [`.dev`/`.com` + GH user taken], `rigmux` [`.dev`/`.com` + GH org taken].)*

---

## 4. Top 3 Recommendations

### 1. `tackloom` (Recommended #1 — Best Non-`-mux` Brand & Craft Metaphor)
- **Pronunciation & CLI Ergonomics:** *TAK-loom* (`tackloom sync`, `tackloom ui`, `tackloom eject`, `~/.config/tackloom/`). Two familiar 4-letter English words; impossible to misspell or mispronounce when spoken aloud on a call or podcast.
- **Meaning:** In equestrian craft, **tack** is the collective word for all harnesses, bridles, and reins; a **loom** holds warp threads in parallel harness frames and weaves one pattern cleanly across all of them. It ages effortlessly when v0.2+ adds shared Instructions and Agent Memory (no "-sync" ceiling, and zero overlap with terminal session multiplexers like `HarnessMux`).
- **Availability:** **100% clean sweep** across `github.com/tackloom`, `crates.io`, `npm`, `PyPI`, `RubyGems`, `Homebrew`, **`tackloom.dev`, `tackloom.sh`, `tackloom.com`, and `tackloom.org`**, zero GitHub lookalikes, and zero trademark hits.

### 2. `reinmux` (Recommended #2 — Best Terminal-Multiplexer CLI Name)
- **Pronunciation & CLI Ergonomics:** *RAYN-muks* (`reinmux sync`, `reinmux ui`, `reinmux doctor`, `~/.config/reinmux/`). Seven letters, crisp two-syllable rhythm echoing `tmux`.
- **Meaning:** Harnesses guide **reins**; `reinmux` multiplexes one canonical set of MCP tools, credentials, and skills across every AI coding agent you drive, while completely avoiding the `harnessctl` / `HarnessMux` naming cluster.
- **Availability:** **100% clean sweep** across `github.com/reinmux`, `crates.io`, `npm`, `PyPI`, `RubyGems`, `Homebrew`, **`reinmux.dev`, `reinmux.sh`, `reinmux.com`, and `reinmux.org`**, zero GitHub lookalikes (`rein-mux` and `reinsmux` also `0`), and zero trademark hits.

### 3. `sleybox` (Recommended #3 — Distinctive Single-Domain Loom-Harness Noun, with `yokemux` as `-mux` Alternative)
- **Pronunciation & CLI Ergonomics:** *SLAY-boks* (`sleybox sync`, `sleybox ui`, `~/.config/sleybox/`). Seven letters, fast alternating-hand typing.
- **Meaning:** On a handloom, threads first pass through the **loom harnesses** and then through the **sley** (reed), which keeps every thread evenly spaced and prevents tangles — paired with **box** (one local box holding your tools, secrets references, and skills). *(If you prefer a more immediately literal `-mux` verb-noun over weaving terminology, **`yokemux`** — coupling multiple harnesses to one yoke — has the exact same 100% clean sweep across all registries, all 4 TLDs including `.com`/`.org`, GitHub, and trademark checks.)*
- **Availability:** **100% clean sweep** across `github.com/sleybox` (and `github.com/yokemux`), all 5 package registries, **`.dev`, `.sh`, `.com`, and `.org`**, zero GitHub lookalikes, and zero trademark hits.

---

## 5. Independent Reviewer Re-Check & Practical Trade-Off Notes (`2026-12-18`)

An independent review re-verified the top three candidates (`tackloom`, `reinmux`, and `sleybox`) across GitHub, `crates.io`, `npm`, `PyPI`, `RubyGems`, Homebrew, and five TLDs (`.dev`, `.sh`, `.com`, `.org`, and `.io`), plus public web and trademark searches:

- **Availability confirmed:** All three (`tackloom`, `reinmux`, `sleybox`) remain clean across every checked registry, GitHub namespace, `.dev`/`.sh`/`.com`/`.org`/`.io` domain, and web/trademark search.
- **Why `tackloom` is the strongest #1 choice:**
  - **`reinmux` caveat:** Spoken aloud or scanned quickly, `reinmux` can read like *"remux"* or suggest a terminal session multiplexer (`tmux` / `zellij`) rather than a cross-harness configuration and tool control plane.
  - **`sleybox` caveat:** Because *sley* is a specialized weaving noun pronounced `/sleɪ/`, listeners unfamiliar with loom parts will frequently type *"slaybox"* on first hearing.
  - **`tackloom` advantage:** Pairs two everyday four-letter English words with unambiguous spelling, clear craft meaning (*tack* = harness gear; *loom* = weaving parallel harness frames together), and room to grow naturally into v0.2+ shared instructions and memory.
- **Formal clearance reminder:** Public web and registry checks reduce collision risk substantially, **but a formal trademark clearance search (USPTO Trademark Search, EUIPO eSearch Plus, WIPO Global Brand Database, or trademark counsel review) is still required before filing any trademark registration.**
