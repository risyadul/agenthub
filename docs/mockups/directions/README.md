# Relay dashboard for AgentHub

**[Open the standalone mockup](mockup.html)** by saving the HTML file and double-clicking it in a browser. Everything runs offline, including the fonts and artwork. No install or local server is needed.

**Relay is the selected direction.** It opens on Overview. Use the sidebar or the navigation above the page on smaller screens. The moon and sun toggle the theme. The top switcher keeps Folio and Matrix available for comparison on Overview and Add MCP server.

## Try the six Relay screens

1. **Overview** shows three pending changes. Select a harness to see its assignments. One update can affect more than one harness.
2. **Add MCP server** stages an HTTP or STDIO connection. Try `npx -y @harbor/mcp` in Command, or enter `npx` and `-y @harbor/mcp` separately. The sample plugin covers `npx -y @lens/mcp` and `https://lens.example/mcp` on Claude Code. AgentHub skips HTTP servers with secret headers on Antigravity in v0.1 to avoid writing plaintext secrets to disk/.bak (`bridge-http` is planned for v0.2). Native per-harness OAuth works on all three harnesses in v0.1, with centralized OAuth planned for v0.2.
3. **Skills** sets Manual only and Hide from slash menu once per skill. Include or exclude each harness separately. Enable both policies and include Antigravity to compare the effective settings and warnings. Try the read-only external skill `inspect-layers` to see the limits.
4. **Sync review** shows a redacted diff for each harness. Resolve the `atlas-db` name collision by renaming it, taking over the native entry or excluding Claude Code. Apply the simulated sync to see restart guidance.
5. **First-run import** groups sample discoveries by name and preserves their harness assignments. Check the items to adopt. Select `archive-notes` to choose between two conflicting copies.
6. **Eject servers** opens a confirmation dialog on Overview. It previews native entries for a single server or all synced servers. The pending Claude Code assignment for `atlas-db` stays out of the preview until sync. This demo covers server ejection only. The CLI also supports `--copy-skills`. Compare the credential options before confirming. Changing an option resets the confirmation.

All actions use fictional data in memory. The sample scan never inspects the device, and the demo never writes credentials or configuration files. Reload to reset.

## Relay screenshots

| Screen | 1440 px | 768 px | 390 px |
| --- | --- | --- | --- |
| Overview | [Light](screenshots/relay-overview-light.png) · [Dark](screenshots/relay-overview-dark.png) | [Light](screenshots/relay-overview-768-light.png) · [Dark](screenshots/relay-overview-768-dark.png) | [Light](screenshots/relay-overview-390-light.png) · [Dark](screenshots/relay-overview-390-dark.png) |
| Add MCP server | [Light](screenshots/relay-add-light.png) · [Dark](screenshots/relay-add-dark.png) | [Light](screenshots/relay-add-768-light.png) · [Dark](screenshots/relay-add-768-dark.png) | [Light](screenshots/relay-add-390-light.png) · [Dark](screenshots/relay-add-390-dark.png) |
| Skills | [Light](screenshots/relay-skills-light.png) · [Dark](screenshots/relay-skills-dark.png) | [Light](screenshots/relay-skills-768-light.png) · [Dark](screenshots/relay-skills-768-dark.png) | [Light](screenshots/relay-skills-390-light.png) · [Dark](screenshots/relay-skills-390-dark.png) |
| Sync review | [Light](screenshots/relay-sync-light.png) · [Dark](screenshots/relay-sync-dark.png) | [Light](screenshots/relay-sync-768-light.png) · [Dark](screenshots/relay-sync-768-dark.png) | [Light](screenshots/relay-sync-390-light.png) · [Dark](screenshots/relay-sync-390-dark.png) |
| First-run import | [Light](screenshots/relay-import-light.png) · [Dark](screenshots/relay-import-dark.png) | [Light](screenshots/relay-import-768-light.png) · [Dark](screenshots/relay-import-768-dark.png) | [Light](screenshots/relay-import-390-light.png) · [Dark](screenshots/relay-import-390-dark.png) |
| Eject dialog | [Light](screenshots/relay-eject-light.png) · [Dark](screenshots/relay-eject-dark.png) | [Light](screenshots/relay-eject-768-light.png) · [Dark](screenshots/relay-eject-768-dark.png) | [Light](screenshots/relay-eject-390-light.png) · [Dark](screenshots/relay-eject-390-dark.png) |

The narrow Eject captures use a taller viewport to show the entire dialog. On shorter screens the dialog scrolls.

| Additional state | 1440 px |
| --- | --- |
| STDIO arguments | [Light](screenshots/relay-add-stdio-light.png) · [Dark](screenshots/relay-add-stdio-dark.png) |
| Claude plugin coverage | [Light](screenshots/relay-add-plugin-light.png) · [Dark](screenshots/relay-add-plugin-dark.png) |
| Read-only external skill | [Light](screenshots/relay-skills-external-light.png) · [Dark](screenshots/relay-skills-external-dark.png) |
| Unsupported policies | [Light](screenshots/relay-skills-warnings-light.png) · [Dark](screenshots/relay-skills-warnings-dark.png) |
| Take over the existing entry | [Light](screenshots/relay-sync-takeover-light.png) · [Dark](screenshots/relay-sync-takeover-dark.png) |
| Restart guidance | [Light](screenshots/relay-sync-restart-light.png) · [Dark](screenshots/relay-sync-restart-dark.png) |
| Choose a skill copy | [Light](screenshots/relay-import-drift-light.png) · [Dark](screenshots/relay-import-drift-dark.png) |
| Plaintext warning | [Light](screenshots/relay-eject-plaintext-light.png) · [Dark](screenshots/relay-eject-plaintext-dark.png) |

## Direction comparison

| Direction | Overview | Add MCP server | Overview at 768 px |
| --- | --- | --- | --- |
| Relay | [Light](screenshots/relay-overview-light.png) · [Dark](screenshots/relay-overview-dark.png) | [Light](screenshots/relay-add-light.png) · [Dark](screenshots/relay-add-dark.png) | [Light](screenshots/relay-overview-768-light.png) |
| Folio | [Light](screenshots/folio-overview-light.png) · [Dark](screenshots/folio-overview-dark.png) | [Light](screenshots/folio-add-light.png) · [Dark](screenshots/folio-add-dark.png) | [Light](screenshots/folio-overview-768-light.png) |
| Matrix | [Light](screenshots/matrix-overview-light.png) · [Dark](screenshots/matrix-overview-dark.png) | [Light](screenshots/matrix-add-light.png) · [Dark](screenshots/matrix-add-dark.png) | [Light](screenshots/matrix-overview-768-light.png) |

### Relay

A sidebar holds inventory counts while the main view leads with the next sync. The form puts targets beside the connection so the effect of switching transports is visible immediately.
Plus Jakarta Sans and IBM Plex Mono sit on cool white and periwinkle in light mode, ink and lavender in dark mode.

### Folio

A wide page pairs a ruled list of harnesses with a detachable-looking slip of pending changes. The same slip summarizes a draft as you move through three numbered form sections.
Instrument Serif headings and DM Sans text use linen, charcoal and rust by day, warm black and apricot by night.

### Matrix

A compact table lines up all three harnesses under their sync states. The review list stays alongside it on desktop, and the form puts a redacted TOML excerpt next to the fields.
Space Grotesk and IBM Plex Mono pair with slate and deep teal in light mode, blue-black and mint in dark mode.

## Run from source

From this folder, use Node 24+ and pnpm 10.32.1. The workspace enforces a seven-day minimum release age without exemptions.

```sh
pnpm install --frozen-lockfile
pnpm dev
```

Choose [Relay](http://127.0.0.1:5173/?direction=relay), [Folio](http://127.0.0.1:5173/?direction=folio) or [Matrix](http://127.0.0.1:5173/?direction=matrix) on the default port. Append `&screen=add&theme=dark` for the dark form. Relay accepts `overview`, `add`, `skills`, `sync`, `import` and `eject` as screen values. Select a harness to inspect its assignments. Counts include pending assignments. A change that affects two harnesses counts once in the queue.

**Use test values only.** This is an in-memory prototype with fictional data. Turn off the secret header to include Antigravity on an HTTP server. Save stages the server for review and discards the password input. Reload resets the examples. The local `0600` secret store handoff (`<data_dir>/secrets.json`), configuration writes (`~/.config/agenthub/`) and sync are simulated.

## Build and capture

```sh
pnpm typecheck
pnpm lint
pnpm build
pnpm mockup
pnpm exec playwright install chromium --only-shell
pnpm verify:mockup
pnpm screenshots
```

`pnpm mockup` regenerates `mockup.html` with the direction switcher and embedded dependency notices. The regular Vite build keeps each direction on its own URL for screenshots.

`pnpm verify:mockup` opens the file directly in offline headless Chromium. It checks all six Relay screens in both themes and the two comparison screens in Folio and Matrix. It also exercises policy changes, redaction, collision resolution, restart guidance, import, eject and switching layouts with a draft open at 768 px. Unexpected requests, page exceptions or console errors fail the check.

The capture script serves the build on a temporary loopback port, uses headless Chromium and closes both processes. It checks for horizontal overflow at 390, 768 and 1440 px, runs automated axe checks through WCAG 2.2 AA, measures Relay secondary button borders at rest and on hover, and exercises the form. Automated checks cover only part of accessibility.

The Base UI controls came from `pnpm exec shadcn add button checkbox input dialog native-select switch -y` with the base-nova registry style. The generated components import `cn` directly. Fontsource packages bundle the type locally. The illustrations and neutral harness monograms (`CL`, `CX`, `AG`) are inline SVG.

## References

- [Tines monitoring](https://mobbin.com/screens/d5f562e4-ebc7-4824-b2a0-bf7424487785) groups totals above a detailed breakdown. Relay uses this order for the pending count and harness rows.
- [folk API settings](https://mobbin.com/screens/f1b02c18-29d2-40d8-89d4-3e24928a215b) separates credential settings from supplementary material. Folio uses that separation for form fields and the draft summary.
- [Tines branch history](https://mobbin.com/screens/0adffc4f-dea8-40ad-a138-0c446a8b6f0c) keeps the change list alongside the work. Matrix pairs its assignment table with a review list in the same way.
