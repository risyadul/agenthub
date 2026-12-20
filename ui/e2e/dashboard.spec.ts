// CI and local verification. Run against the actual embedded binary.
// Keep bootstrap output and every credential inside this process.
import { chromium, type Locator, type Page } from 'playwright'
import { AxeBuilder } from '@axe-core/playwright'
import { spawn, spawnSync } from 'node:child_process'
import { createInterface } from 'node:readline'
import { randomUUID } from 'node:crypto'
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  writeFileSync,
  readdirSync,
  lstatSync,
  realpathSync,
  rmSync,
  chmodSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, resolve } from 'node:path'
import assert from 'node:assert/strict'
import type { Review } from '../src/api/generated.ts'

const root = resolve(import.meta.dirname, '../..')
const windows = process.platform === 'win32'
const binary = resolve(
  process.argv[2] ?? root + '/target/release/agenthub' + (windows ? '.exe' : ''),
)
const screens = root + '/target/pr14-screenshots'
mkdirSync(screens, { recursive: true })
const home = realpathSync(mkdtempSync(resolve(tmpdir(), 'relay-')))
const config = home + (windows ? '/APPDATA/agenthub/config/' : '/.config/agenthub/')
const data = resolve(home, 'data')
const file = home + '/.claude.json'
const env = {
  HOME: home,
  USERPROFILE: home,
  APPDATA: resolve(home, 'APPDATA'),
  LOCALAPPDATA: resolve(home, 'LOCALAPPDATA'),
  PATH: resolve(home, 'bin'),
  AMBIENT: randomUUID(),
}
const secrets = [randomUUID(), randomUUID(), randomUUID(), env.AMBIENT]
const safe = (text: string) =>
  !secrets.some((value) => text.includes(value) || text.includes(value.slice(0, 12)))
const flags = ['--data-dir', data]
const managed = `schema_version=1
[servers.library]
command='library'
secret_env={ACCESS='secret://library/ACCESS',AMBIENT='env://AMBIENT'}
[servers.search]
command='search'
args=['serve']
`

function write(path: string, body: string) {
  mkdirSync(dirname(path), { recursive: true, mode: 0o700 })
  writeFileSync(path, body, { mode: 0o600 })
}
function assertRestricted(path: string) {
  if (!windows) {
    assert.equal(lstatSync(path).mode & 0o777, 0o600)
    return
  }
  const check = spawnSync(
    'powershell.exe',
    [
      '-NoProfile',
      '-NonInteractive',
      '-Command',
      `
    $ErrorActionPreference = 'Stop'
    $acl = Get-Acl -LiteralPath $env:RELAY_FIXTURE
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User
    if (!$acl.AreAccessRulesProtected -or $acl.GetOwner([Security.Principal.SecurityIdentifier]) -ne $sid) { exit 1 }
    $rules = $acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])
    if (!$rules.Count -or ($rules | Where-Object { $_.IdentityReference -ne $sid })) { exit 1 }
  `,
    ],
    { env: { ...process.env, RELAY_FIXTURE: path } },
  )
  assert.equal(check.status, 0, 'Current user SID and protected DACL required')
}
function seed() {
  // Let the binary create the configuration root with its native ACL.
  assert.equal(
    spawnSync(binary, [...flags, 'init'], { env }).status,
    0,
    'Fixture initialization failed',
  )
  // Seed all three native files via restricted CAS, so writing the fixture
  // preserves a current-user owner even under an elevated Windows token.
  write(config + 'hub.toml', "schema_version=1\nenabled_harnesses=['claude','codex','antigravity']")
  for (const servers of ["\n[servers.seed]\ncommand='seed'", '']) {
    write(config + 'mcp.toml', 'schema_version=1' + servers)
    assert.equal(spawnSync(binary, [...flags, 'sync'], { env }).status, 0)
  }
  if (windows)
    for (const target of [
      file,
      home + '/.codex/config.toml',
      home + '/.gemini/config/mcp_config.json',
    ])
      assertRestricted(target)
  write(config + 'hub.toml', 'schema_version=1')
  write(config + 'mcp.toml', managed)
  write(config + 'skills/code-review/SKILL.md', 'Review code changes.')
  write(
    file,
    JSON.stringify({
      mcpServers: {
        docs: { command: 'local-docs', env: { INPUT: secrets[1] } },
        issues: {
          type: 'http',
          url: 'https://issues.example.invalid/mcp',
          headers: { Authorization: secrets[2] },
        },
      },
    }),
  )
  for (const args of [['secret', 'set', 'library/ACCESS'], ['sync']]) {
    const result = spawnSync(binary, [...flags, ...args], { env, input: secrets[0] })
    assert.equal(result.status, 0, 'Fixture setup failed')
    assert(safe(String(result.stdout) + String(result.stderr)))
  }
  write(config + 'hub.toml', "schema_version=1\nenabled_harnesses=['claude','codex','antigravity']")
  write(
    config + 'mcp.toml',
    managed +
      `[servers.docs]
command='shared-docs'
[servers.staged]
command='staged-only'
[servers.tracker]
url='https://example.invalid/tools'
secret_headers={Authorization='secret://tracker/HEADER'}
`,
  )
  write(home + '/.codex/config.toml', '[plugins."tools@local"]\nenabled=true\n')
  write(
    home + '/.codex/plugins/cache/local/tools/1/.mcp.json',
    readFileSync(root + '/crates/hub-adapters/tests/fixtures/codex/plugin.json', 'utf8'),
  )
  write(config + 'skills/release-notes/SKILL.md', 'Write release notes.')
  write(config + 'skills/test-plan/SKILL.md', 'Plan tests.')
}
// Include mtimes, modes and directory entries. Do not follow skill links.
function tree(path = home): string {
  const stat = lstatSync(path)
  return [
    path,
    stat.mode,
    stat.mtimeMs,
    stat.isDirectory()
      ? readdirSync(path)
          .sort()
          .map((name) => tree(path + '/' + name))
          .join('')
      : '',
  ].join('|')
}

let minimumText = Infinity,
  minimumBorder = Infinity,
  measurements = 0,
  scans = 0,
  stage = 'setup'
async function accessibility(page: Page, modal: boolean) {
  const panel = page.locator(modal ? 'dialog[open]' : 'body')
  const overflow = await panel.evaluate((el) =>
    [el, ...el.querySelectorAll('*')]
      .filter(
        (e) => e.clientWidth > 0 && e.scrollWidth > e.clientWidth + 1 && !e.closest('svg,.sr-only'),
      )
      .map((e) => e.tagName + '.' + e.className),
  )
  assert.deepEqual(overflow, [])
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth))
  const result = await new AxeBuilder({ page })
    .withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa'])
    .analyze()
  assert.deepEqual(
    result.violations.map((v) => [v.id, v.nodes.map((n) => n.target)]),
    [],
  )
  scans++
  // Canvas converts modern CSS color spaces to sRGB. Check all visible
  // text, including larger labels that axe tests against a lower threshold.
  const inspect = (root: Element) => {
    const c = document.createElement('canvas').getContext('2d', { willReadFrequently: true })!
    function luminance(css: string) {
      c.clearRect(0, 0, 1, 1)
      c.fillStyle = css
      c.fillRect(0, 0, 1, 1)
      const [r, g, b] = Array.from(c.getImageData(0, 0, 1, 1).data)
        .map((v) => v / 255)
        .map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4))
      return r * 0.2126 + g * 0.7152 + b * 0.0722
    }
    function background(e: Element): string {
      const color = getComputedStyle(e).backgroundColor
      return color === 'rgba(0, 0, 0, 0)' && e.parentElement ? background(e.parentElement) : color
    }
    function ratio(a: string, b: string) {
      const x = luminance(a),
        y = luminance(b)
      return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05)
    }
    let text = Infinity,
      border = Infinity
    for (const el of [root, ...root.querySelectorAll('*')]) {
      if (!el.getClientRects().length || el.closest('svg,.sr-only,option,[hidden]')) continue
      const style = getComputedStyle(el)
      if (style.visibility !== 'visible') continue
      const bg = background(el)
      if (
        el.matches('input:not([type=radio],[type=checkbox]),textarea,select') ||
        [...el.childNodes].some((n) => n.nodeType === 3 && n.textContent?.trim())
      ) {
        text = Math.min(text, ratio(style.color, bg))
        if (el.matches(':placeholder-shown'))
          text = Math.min(text, ratio(getComputedStyle(el, '::placeholder').color, bg))
      }
      if (
        el.matches(
          '.secondary,[data-slot=input],[data-slot=checkbox],select,textarea,input[type=radio]',
        )
      ) {
        if (!parseFloat(style.borderTopWidth)) throw Error('Missing control border')
        border = Math.min(border, ratio(style.borderTopColor, background(el.parentElement!)))
        if (!el.matches('[data-checked]'))
          border = Math.min(border, ratio(style.borderTopColor, bg))
      }
    }
    return { text, border }
  }
  const rest = await panel.evaluate(inspect)
  minimumText = Math.min(minimumText, rest.text)
  minimumBorder = Math.min(minimumBorder, rest.border)
  const controls = panel.locator(
    '.secondary:visible,[data-slot=input]:visible,[data-slot=checkbox]:visible,select:visible,textarea:visible,input[type=radio]:visible',
  )
  for (const control of await controls.all()) {
    await control.hover({ force: true })
    const hover = await control.evaluate(inspect)
    minimumBorder = Math.min(minimumBorder, hover.border)
    minimumText = Math.min(minimumText, hover.text)
    measurements++
  }
  assert(minimumText >= 4.5, 'Text contrast ' + minimumText)
  assert(minimumBorder >= 3, 'Control contrast ' + minimumBorder)
}

async function audit() {
  seed()
  const browser = await chromium.launch()
  const server = spawn(binary, [...flags, 'ui', '--no-open'], {
    env,
    stdio: ['ignore', 'pipe', 'pipe'],
  })
  const errors: string[] = []
  server.stderr.on('data', (chunk) => {
    if (!safe(String(chunk))) errors.push('stderr')
  })
  try {
    const lines = createInterface({ input: server.stdout })[Symbol.asyncIterator]()
    const url = (await lines.next()).value!
    const code = (await lines.next()).value!.split(' ').at(-1)!
    assert(/^http:\/\/127\.0\.0\.1:\d+\/$/.test(url))
    const context = await browser.newContext({ reducedMotion: 'reduce', serviceWorkers: 'block' })
    const page = await context.newPage()
    page.setDefaultTimeout(15000)
    const responses: Promise<void>[] = []
    context.on('request', (request) => {
      if (!request.url().startsWith(url)) errors.push('external')
    })
    await context.route('**/*', (route) =>
      route.request().url().startsWith(url) ? route.continue() : route.abort(),
    )
    page.on('websocket', () => errors.push('websocket'))
    page.on('pageerror', () => errors.push('page error'))
    page.on('console', (m) => {
      if (m.type() === 'error' || !safe(m.text())) errors.push('console')
    })
    page.on('response', (response) => {
      if (response.url().includes('/api/'))
        responses.push(
          response
            .text()
            .then((text) => {
              if (!safe(text)) errors.push('API leak')
              if (!response.ok()) errors.push('unexpected response ' + response.status())
            })
            .catch(() => {
              errors.push('unreadable response')
            }),
        )
    })
    await page.goto(url)
    await page.locator('#code').fill(code)
    await page.keyboard.press('Enter')
    await page.locator('.banner').waitFor()
    const token = await page.evaluate(() => sessionStorage.getItem('agenthub.session'))
    assert(token)
    async function post(path: string, body: object, expected = 200): Promise<Review> {
      const response = await fetch(url + 'api/v1/' + path, {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          Origin: new URL(url).origin,
          Authorization: 'Bearer ' + token,
          'X-AgentHub-CSRF': '1',
        },
        body: JSON.stringify(body),
      })
      assert.equal(response.status, expected, path)
      const text = await response.text()
      assert(safe(text))
      return expected === 200 ? JSON.parse(text) : (undefined as never)
    }
    async function clean() {
      const html = await page.content()
      const stored = await page.evaluate(() =>
        JSON.stringify([
          sessionStorage,
          localStorage,
          document.cookie,
          ...Array.from(
            document.querySelectorAll('input,textarea'),
            (el) => (el as HTMLInputElement).value,
          ),
        ]),
      )
      assert(safe(html) && safe(stored) && !html.includes(code) && !stored.includes(code))
      assert.equal((await context.cookies()).length, 0)
      assert(
        await page.evaluate(
          () =>
            !document.querySelector(
              'img,svg image,svg use,svg:not(.lucide,.mark,.traces,.brand svg)',
            ) &&
            ![...document.querySelectorAll('svg')].some((el) =>
              /github|openai|anthropic|google|claude|gemini|codex|antigravity/i.test(el.outerHTML),
            ),
        ),
      )
      assert.deepEqual(errors, [])
    }

    stage = 'read-only API'
    const before = tree()
    const preview = await post('sync/preview', {})
    const harness = (id: string) => preview.harnesses.find((h) => h.id === id)!
    assert(harness('codex').diff.includes('[mcp_servers.staged]'))
    assert(harness('codex').notices.some((n) => n.includes('COVERED_BY_PLUGIN')))
    assert(harness('antigravity').notices.some((n) => n.includes('SKIPPED_NO_HEADERS_HELPER')))
    assert.deepEqual(harness('claude').collisions, ['docs'])
    const decision = (resolution: string) => ({
      resolutions: [{ harness: 'claude', server: 'docs', resolution }],
    })
    for (const action of ['rename:guide', 'exclude', 'takeover']) {
      const review = await post('sync/preview', decision(action))
      const diff = review.harnesses.find((h) => h.id === 'claude')!.diff
      assert.equal(diff.includes('guide'), action === 'rename:guide')
      assert.equal(diff.includes('local-docs'), action === 'takeover')
      if (action === 'takeover') assert(diff.includes('<REDACTED>'))
      for (const row of review.harnesses.filter((h) => h.id !== 'codex')) {
        assert(!/^[ +\-]\s*\/\//m.test(row.diff))
        for (const sign of ['+', '-']) {
          const side = row.diff
            .split('\n')
            .slice(3)
            .filter((line) => line[0] === ' ' || line[0] === sign)
            .map((line) => line.slice(1))
            .join('\n')
          assert(JSON.parse(side).mcpServers)
        }
      }
    }
    const plaintext = { secrets_policy: 'materialize-plaintext', confirmed: true }
    await post('sync/rollback', plaintext, 400)
    await post('eject', { ...plaintext, dry_run: false }, 400)
    await post('eject', { dry_run: true, server: 'staged' }, 422)
    for (const policy of ['env-placeholders', 'omit', 'materialize-plaintext']) {
      const plan = await post('eject', { dry_run: true, secrets_policy: policy, copy_skills: true })
      assert.deepEqual(plan.servers, ['library', 'search'])
      assert(!JSON.stringify(plan).includes('staged'))
      const native = JSON.parse(plan.harnesses[0].native).mcpServers
      assert(native.search && !!native.library === (policy !== 'omit'))
    }
    assert(tree() === before, 'Preview mutated disk')

    const nav = (name: string) =>
      page.locator('nav button').filter({ hasText: new RegExp('^' + name) })
    const dialog = page.getByRole('dialog')
    const views = {
      Overview: '.banner',
      MCP: '.editor',
      Skills: '.library',
      Import: '.scan',
      Sync: '.collision',
      Eject: 'dialog[open] .native .patch',
    }
    for (const theme of ['light', 'dark']) {
      if (theme === 'dark') await page.locator('.theme').click()
      for (const width of [1440, 1024, 768, 390]) {
        await page.setViewportSize({ width, height: 900 })
        for (const [name, selector] of Object.entries(views)) {
          stage = [name, width, theme].join('-')
          await nav(name).click()
          await page.locator(selector).first().waitFor()
          await page.mouse.move(0, 0)
          await page.evaluate(() => document.fonts.ready)
          const modal = name === 'Eject'
          if (modal) assert(!(await dialog.innerText()).includes('staged-only'))
          await clean()
          await accessibility(page, modal)
          await page.mouse.move(0, 0)
          await page.evaluate(() => {
            window.scrollTo(0, 0)
            document
              .querySelectorAll('dialog,.native,.library>div')
              .forEach((el) => el.scrollTo(0, 0))
          })
          if (width === 390 || width === 1440) {
            if (modal) await page.setViewportSize({ width, height: width === 390 ? 2100 : 1050 })
            await page.screenshot({
              path: screens + '/' + stage + '.png',
              fullPage: !modal,
              animations: 'disabled',
            })
          }
          if (modal) {
            await page.keyboard.press('Tab')
            assert(await dialog.evaluate((el) => el.contains(document.activeElement)))
            await page.keyboard.press('Escape')
            await page.locator('dialog.eject').waitFor({ state: 'detached' })
            assert(await nav('Eject').evaluate((el) => el === document.activeElement))
          }
        }
      }
    }

    const press = (key: string) => page.keyboard.press(key)
    async function focused(target: Locator) {
      return target.evaluate((el) => el === document.activeElement)
    }
    async function tabTo(target: Locator, limit = 55) {
      await target.waitFor()
      for (let i = 0; i < limit && !(await focused(target)); i++) await press('Tab')
      assert(
        await target.evaluate((el) => {
          const style = getComputedStyle(el)
          const rect = el.getBoundingClientRect()
          return (
            el.matches(':focus-visible') &&
            parseFloat(style.outlineWidth) >= 2 &&
            style.outlineStyle !== 'none' &&
            rect.top < innerHeight &&
            rect.bottom > 0
          )
        }),
        'Keyboard target missing or focus ring not visible',
      )
    }
    async function open(name: string) {
      stage = 'keyboard ' + name + ' ' + page.viewportSize()?.width
      await tabTo(nav(name))
      await press('Enter')
    }
    const collision = page.getByLabel('Resolve docs on Claude Code')
    const txSelect = page.locator('.rollback select')
    // No focus(), mouse navigation or synthetic click in this pass.
    for (const width of [1440, 1024, 768, 390]) {
      await page.setViewportSize({ width, height: 900 })
      await open('Overview')
      await tabTo(page.locator('.harness').first())
      await press('Enter')
      await dialog.waitFor()
      await press('Escape')
      await dialog.waitFor({ state: 'hidden' })
      assert(await focused(page.locator('.harness').first()))

      await open('MCP')
      await tabTo(page.getByLabel('Server ID'))
      await page.keyboard.type('keyboard-test')
      const stdio = page.getByRole('button', { name: 'STDIO' })
      await tabTo(stdio, 2)
      await press('Space')
      assert.equal(await stdio.getAttribute('aria-pressed'), 'true')
      await open('Skills')
      await tabTo(page.getByLabel('Find a skill'))
      await page.keyboard.type('review')
      const manual = page.getByRole('switch', { name: 'Manual only' })
      await tabTo(manual)
      const previous = await manual.isChecked()
      await press('Space')
      assert.notEqual(await manual.isChecked(), previous)
      await open('Import')
      const issues = page.getByRole('checkbox', { name: 'Import server issues' })
      await tabTo(issues)
      assert(await issues.isChecked())
      await press('Space')
      assert(!(await issues.isChecked()))
      await press('Space')
      assert(await issues.isChecked())
      const imports = page.getByRole('checkbox', { name: /Apply only the selected servers/ })
      await tabTo(imports)
      const confirmImport = page.getByRole('button', { name: 'Confirm import' })
      assert(await confirmImport.isDisabled())
      await press('Space')
      await tabTo(confirmImport, 1)
      await open('Sync')
      await tabTo(collision)
      await press('r')
      const alias = page.getByLabel('Alias for docs on Claude Code')
      await tabTo(alias, 1)
      await page.keyboard.type('guide')
      await page.locator('.patch').filter({ hasText: 'guide' }).waitFor()
      await tabTo(page.getByRole('button', { name: 'Apply sync' }), 1)
      await tabTo(txSelect, 1)
      const selected = page.locator('.transaction-id')
      assert.equal(await selected.textContent(), await txSelect.inputValue())
      assert(
        await selected.evaluate(
          (el) =>
            el.scrollWidth <= el.clientWidth + 1 && getComputedStyle(el).userSelect !== 'none',
        ),
      )
      await press('End')
      await tabTo(page.getByRole('button', { name: 'Roll back transaction' }), 1)
      await open('Eject')
      await dialog.locator('.patch').first().waitFor()
      await tabTo(dialog.getByLabel('Servers to eject'), 1)
      await tabTo(dialog.getByRole('radio', { name: /^Environment variables/ }), 1)
      await press('ArrowDown')
      await dialog.locator('.patch').first().waitFor()
      assert(await dialog.getByRole('radio', { name: /Remove servers/ }).isChecked())
      await tabTo(dialog.getByRole('checkbox', { name: /I confirm/ }))
      await press('Space')
      assert(await dialog.getByRole('button', { name: 'Confirm eject' }).isEnabled())
      await press('Escape')
      await page.locator('dialog.eject').waitFor({ state: 'detached' })
      assert(await focused(nav('Eject')))
      await clean()
    }
    console.log('Keyboard-only navigation and controls passed on six screens at four widths.')

    stage = 'keyboard and confirmation reset'
    await page.keyboard.press('Enter')
    const confirm = dialog.getByRole('checkbox', { name: /I accept|I confirm/ })
    const button = dialog.getByRole('button', { name: 'Confirm eject' })
    const check = async () => {
      await dialog.locator('.native .patch').first().waitFor()
      await confirm.focus()
      await page.keyboard.press('Space')
      assert(await button.isEnabled())
    }
    await dialog.getByRole('radio', { name: /Write plaintext/ }).check()
    await check()
    await dialog.getByLabel('Servers to eject').selectOption('library')
    assert(await button.isDisabled())
    await check()
    await dialog.getByRole('checkbox', { name: /Copy all/ }).click()
    assert(await button.isDisabled())
    await check()
    await dialog.getByRole('radio', { name: /Remove servers/ }).check()
    assert(await button.isDisabled())
    await clean()
    await page.keyboard.press('Escape')
    await page.locator('dialog.eject').waitFor({ state: 'detached' })

    stage = 'confirmed sync and rollback'
    await tabTo(collision)
    await press('t')
    await page.locator('.patch .removed').filter({ hasText: 'local-docs' }).waitFor()
    await tabTo(page.getByRole('button', { name: 'Apply sync' }))
    await press('Enter')
    await page.getByText('Restart to load server changes').waitFor()
    await page
      .getByRole('option', { name: /Latest · Skills/ })
      .first()
      .waitFor({ state: 'attached' })
    await page.locator('.collision').waitFor({ state: 'detached' })
    assert(!readFileSync(file, 'utf8').includes(secrets[1]))
    await clean()
    const history = (await post('sync/preview', {})).rollback
    const tx = history.find((t) => t.plaintext_available)!
    assert(tx)
    await tabTo(txSelect)
    await page.keyboard.type('Claude Code')
    assert((await txSelect.inputValue()) === tx.id, 'keyboard selection did not reach takeover')
    await tabTo(page.getByRole('checkbox', { name: /Restore plaintext/ }), 1)
    await press('Space')
    const rollback = page.getByRole('button', { name: 'Roll back transaction' })
    assert(await rollback.isDisabled())
    await tabTo(page.getByRole('checkbox', { name: /I accept/ }), 1)
    await press('Space')
    if (!windows) chmodSync(file, 0o644)
    await tabTo(rollback, 1)
    await press('Enter')
    await page.getByText('Rollback complete').waitFor()
    await page.locator('.collision').waitFor()
    assertRestricted(file)
    assert(readFileSync(file, 'utf8').includes(secrets[1]))
    await clean()

    stage = 'plaintext eject'
    await nav('Eject').click()
    await dialog.getByLabel('Servers to eject').selectOption('library')
    await dialog.getByRole('radio', { name: /Write plaintext/ }).check()
    await check()
    if (!windows) chmodSync(file, 0o644)
    const refreshed = page.waitForResponse(url + 'api/v1/sync/preview')
    await button.click()
    await dialog.getByText('Eject complete').waitFor()
    assertRestricted(file)
    const native = readFileSync(file, 'utf8')
    assert(native.includes(secrets[0]) && !native.includes(env.AMBIENT))
    const agy = JSON.parse(readFileSync(home + '/.gemini/config/mcp_config.json', 'utf8'))
      .mcpServers.library
    assert(
      agy.command === 'library' &&
        agy.env.ACCESS === secrets[0] &&
        !Object.hasOwn(agy.env, 'AMBIENT'),
    )
    for (const name of readdirSync(data + '/backups'))
      assert(safe(readFileSync(data + '/backups/' + name, 'utf8')))
    // Ejecting one server leaves the others owned, even when its
    // definition still exists in the editable file.
    await refreshed
    const remaining = await post('eject', { dry_run: true })
    assert(!remaining.servers.includes('library') && remaining.servers.includes('search'))
    const omitPlan = await post('eject', {
      dry_run: true,
      secrets_policy: 'omit',
      copy_skills: true,
    })
    const omitted = await post('eject', {
      revision: omitPlan.revision,
      dry_run: false,
      confirmed: true,
      secrets_policy: 'omit',
      copy_skills: true,
    })
    assert(omitted.transactions.length > 0)
    assert.equal((await post('eject', { dry_run: true })).servers.length, 0)
    assert(!lstatSync(home + '/.claude/skills/code-review').isSymbolicLink())
    stage = 'copied skill rollback'
    await press('Escape')
    await page.locator('dialog.eject').waitFor({ state: 'detached' })
    await open('Overview')
    await open('Sync')
    await page.getByText(/Sync blocked by a standalone/).waitFor()
    assert(await page.getByRole('button', { name: 'Apply sync' }).isDisabled())
    assert((await txSelect.inputValue()) === omitted.transactions.at(-1))
    await tabTo(rollback)
    await press('Enter')
    await page.getByText('Rollback complete').waitFor()
    await page.locator('.collision').first().waitFor()
    assert(
      JSON.parse(readFileSync(data + '/state.json', 'utf8')).skills.links.claude['code-review'],
    )
    await Promise.all(responses)
    await clean()
    assert.equal(scans, 48)
    console.log(
      scans,
      'axe scans passed,',
      measurements,
      'hover checks. Minimum text',
      minimumText.toFixed(3),
      'and control border',
      minimumBorder.toFixed(3),
    )
    console.log(
      'API, keyboard and transaction checks passed. Zero violations, overflow, console or page errors, external requests, vendor logos and canary leaks.',
    )
  } finally {
    server.kill()
    await browser.close()
  }
}
try {
  await audit()
  await import('./review.spec.ts')
} catch (error) {
  // Playwright exceptions may contain form input or page contents.
  console.error('Dashboard check failed at', stage)
  if (error instanceof assert.AssertionError && safe(error.message)) console.error(error.message)
  console.error(
    error instanceof Error
      ? error.stack
          ?.split('\n')
          .filter((line) => line.startsWith('    at ') && line.includes('.ts'))
          .join('\n')
      : 'Failure',
  )
  process.exitCode = 1
} finally {
  rmSync(home, { recursive: true, force: true })
}
