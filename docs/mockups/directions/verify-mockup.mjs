import assert from 'node:assert/strict'
import console from 'node:console'
import { URL } from 'node:url'
import { chromium } from 'playwright'

const file = new URL('./mockup.html', import.meta.url).href
const browser = await chromium.launch({ headless: true, args: ['--disable-gpu'] })
const errors = []
try {
  const page = await browser.newPage({ offline: true, viewport: { width: 1440, height: 900 } })
  page.setDefaultTimeout(10000)
  page.on('console', (message) => {
    if (message.type() === 'error') errors.push(message.text())
  })
  page.on('pageerror', (error) => errors.push(error.message))
  page.on('request', (request) => {
    if (request.url() !== file && !request.url().startsWith('data:')) {
      errors.push('Unexpected resource: ' + request.url())
    }
  })
  await page.goto(file)
  const button = (name) => page.getByRole('button', { name, exact: true })
  const switcher = page.getByRole('group', { name: 'Mockup direction' })
  const layouts = { Relay: '.banner', Folio: '.hills', Matrix: '.matrix-table' }

  async function checkScreen(name, adding, dark) {
    const title = adding ? 'Add MCP server' : 'Overview'
    await page.getByRole('heading', { level: 1, name: title, exact: true }).waitFor()
    await page.locator(adding ? 'input[type=password]' : layouts[name]).waitFor()
    await button(dark ? 'Use light mode' : 'Use dark mode').waitFor()
    assert.equal(await switcher.getByRole('button', { pressed: true }).innerText(), name)
    assert.equal(
      await page.locator('html').getAttribute('class'),
      name.toLowerCase() + (dark ? ' dark' : ''),
    )
    assert(
      await page.evaluate(async () => {
        const doc = globalThis.document
        await doc.fonts.ready
        const faces = [...doc.fonts]
        return (
          faces.some((face) => face.status === 'loaded') &&
          faces.every((face) => face.status !== 'error') &&
          doc.documentElement.scrollWidth <= globalThis.innerWidth
        )
      }),
    )
  }

  for (const name of Object.keys(layouts)) {
    await button(name).click()
    await checkScreen(name, false, false)
    await button('Use dark mode').click()
    await checkScreen(name, false, true)
    await page.getByRole('main').getByRole('button', { name: 'Add MCP server' }).click()
    await checkScreen(name, true, true)
    await button('Use light mode').click()
    await checkScreen(name, true, false)
    await button('Cancel').click()
    console.log(name, 'passed Overview and Add MCP server in light and dark')
  }
  await page.setViewportSize({ width: 768, height: 900 })
  await page.getByRole('main').getByRole('button', { name: 'Add MCP server' }).click()
  await page.getByLabel('Server ID').fill('offline-demo')
  for (const name of Object.keys(layouts)) {
    await button(name).click()
    await checkScreen(name, true, false)
    assert.equal(await page.getByLabel('Server ID').inputValue(), 'offline-demo')
  }
  await page.getByLabel('Secret value').fill('demo-only')
  await button('Save server').click()
  await page.getByRole('dialog').getByText('offline-demo').waitFor()
  await page.keyboard.press('Escape')
  await button('Relay').click()
  const go = async (name) => {
    await page.getByRole('navigation').getByRole('button', { name, exact: true }).click()
    await page.getByRole('heading', { level: 1, name, exact: true }).waitFor()
  }
  const harness = (name) => page.locator('.review-tabs').getByRole('button', { name })
  const apply = page.getByRole('button', { name: /Apply sync/ })
  for (const screen of ['Skills', 'Sync review', 'First-run import']) {
    await go(screen)
    await button('Use dark mode').click()
    await page.locator('html.relay.dark').waitFor()
    await button('Use light mode').click()
  }
  const openEject = async () => {
    await go('Overview')
    await button('Eject servers').click()
    await page.getByRole('dialog', { name: 'Eject servers' }).waitFor()
  }
  const restoreRows = page.locator('.restore article')
  await button('Use dark mode').click()
  await openEject()
  await page.getByRole('dialog').waitFor()
  await page.keyboard.press('Escape')
  await button('Use light mode').click()
  await openEject()
  assert.doesNotMatch(await restoreRows.first().innerText(), /atlas-db/)
  assert.match(await restoreRows.nth(1).innerText(), /atlas-db/)
  await page.keyboard.press('Escape')
  await go('Add MCP server')
  await page.getByLabel('Endpoint URL').fill('https://LENS.example:443/mcp/')
  const claude = page.getByRole('checkbox', { name: /Claude Code/ })
  assert(await claude.isDisabled())
  await button('STDIO').click()
  await page.getByLabel('Command', { exact: true }).fill('npx -y @lens/mcp')
  assert(await claude.isDisabled())
  await page.getByText('Covered by plugin').waitFor()
  await page.getByLabel('Command', { exact: true }).fill('npx -y @harbor/mcp')
  assert(await claude.isChecked())
  await page.getByLabel('Server ID').fill('harbor-cli')
  await page.getByRole('checkbox', { name: 'Use secret' }).uncheck()
  const args = page.getByLabel('Arguments')
  const save = button('Save server')
  for (const input of [
    '--api-key fake-token',
    '--token',
    '--password=demo',
    '-H',
    '-H=demo',
    '--header',
    'sk-demo',
    'ghp_demo',
    'Bearer demo',
    'postgresql://user:pass@host/db',
    'https://user:pass@host/mcp',
    'https://host/mcp?option=demo',
    'a1b2c3d4e5f6g7h8i9j0k1l2',
    '-a1b2c3d4e5f6g7h8i9j0k1l2',
    '-a1b2c3d4e5f6g7h8i9j0k1l2==',
    '--a1b2c3d4e5f6g7h8i9j0k1l2',
    '--a1b2c3d4e5f6g7h8i9j0k1l2==',
    '--flag=a1b2c3d4e5f6g7h8i9j0k1l2',
    '--flag=a1b2c3d4e5f6g7h8i9j0k1l2==',
  ]) {
    await args.fill(input)
    assert(await save.isDisabled(), 'Expected rejection of ' + input)
  }
  for (const input of [
    '--max-old-space-size=4096',
    '--http2-max-session-memory',
    '--path "demo path"',
  ]) {
    await args.fill(input)
    assert(await save.isEnabled(), 'Expected acceptance of ' + input)
  }
  await button('Save server').click()
  assert.match(await page.locator('.diffs').innerText(), /@harbor\/mcp/)
  assert.match(await page.locator('.diffs').innerText(), /"demo path"/)
  await openEject()
  assert.doesNotMatch(await page.getByRole('dialog').innerText(), /harbor-cli/)
  await button('Cancel').click()
  await go('Skills')
  await page.getByLabel('Filter skills').fill('nothing-matches')
  await button('Clear filter').click()
  const manual = page.getByRole('switch', { name: 'Manual only' })
  assert(await manual.isChecked())
  await manual.click()
  assert.equal(await page.locator('.policy-grid').getByText('Automatic').count(), 2)
  await manual.click()
  await page.getByRole('switch', { name: 'Hide from slash menu' }).click()
  await page.getByRole('checkbox', { name: 'Include Antigravity' }).check()
  await page.getByText(/Exclude Antigravity if auto-trigger is unsafe/).waitFor()
  await page.getByText(/Codex still lists/).waitFor()
  const rows = page.locator('.policy-grid:not(.heads)')
  assert.match(await rows.nth(0).innerText(), /Hidden/)
  assert.match(await rows.nth(1).innerText(), /Visible/)
  assert.match(await rows.nth(2).innerText(), /Automatic/)
  await button('inspect-layers').click()
  assert(await manual.isDisabled())
  await button('Review changes').click()
  assert(await apply.isDisabled())
  await harness('Antigravity').click()
  await page.getByText('review-patch', { exact: true }).waitFor()
  await harness('Codex').click()
  assert.match(await page.locator('.diffs').innerText(), /allow_implicit_invocation: false/)
  await harness('Claude Code').click()
  assert.match(await page.locator('.diffs').innerText(), /user-invocable: false/)
  const conflict = page.getByLabel('Resolve atlas-db conflict')
  await conflict.selectOption('skip')
  assert(!(await page.locator('.diffs').innerText()).includes('atlas-db'))
  await conflict.selectOption('takeover')
  assert.match(await page.locator('.diffs').innerText(), /TOKEN.*<REDACTED>/)
  await conflict.selectOption('rename')
  const alias = page.getByLabel('Claude Code alias')
  await alias.fill('PIXEL-KIT')
  assert(await apply.isDisabled())
  assert.doesNotMatch(await page.locator('.diffs').innerText(), /PIXEL-KIT/i)
  await alias.fill('atlas-custom')
  await page.getByText('atlas-custom', { exact: true }).waitFor()
  await apply.click()
  await page.getByText('Restart to load server changes').waitFor()
  await button('Back to overview').click()
  await page.getByText('All harnesses in sync').waitFor()

  await go('First-run import')
  for (const label of ['old-maps', 'node_repl', 'lens-kit', 'legacy-feed'])
    await page.locator('.unmanaged').getByText(label, { exact: true }).waitFor()
  await button('Select all').click()
  await button('Skip all').click()
  const adopt = page.getByRole('button', { name: /Adopt selected/ })
  assert(await adopt.isDisabled())
  await page.getByLabel('Adopt archive-notes').check()
  assert(await adopt.isDisabled())
  await page.getByLabel('Keep skill copy').selectOption('Antigravity')
  await page.getByLabel('Adopt pine-repo').check()
  await adopt.click()
  const diff = page.locator('.diffs')
  assert.match(await diff.innerText(), /Keep the Antigravity copy/)
  assert.doesNotMatch(await diff.innerText(), /mesh-inspector/)
  await apply.click()
  await go('Add MCP server')
  await page.getByLabel('Secret value').fill('private-demo-value')
  await button('Save server').click()
  assert.match(await diff.innerText(), /harbor-api/)
  assert.match(await diff.innerText(), /mcp-headers harbor-api --data-dir/)
  assert.match(await diff.innerText(), /<REDACTED>/)
  assert.doesNotMatch(await page.content(), /private-demo-value/)
  await openEject()
  assert.match(await restoreRows.first().innerText(), /atlas-custom/)
  assert.doesNotMatch(await page.getByRole('dialog').innerText(), /harbor-api/)
  await button('Cancel').click()
  await go('Sync review')
  await apply.click()
  await openEject()
  await page.getByLabel('Servers to eject').selectOption('harbor-api')
  assert(await button('Confirm eject').isDisabled())
  await page.getByRole('radio', { name: /Write plaintext/ }).check()
  await page.getByText('Backups can expose plaintext credentials').waitFor()
  await page.getByRole('checkbox').check()
  await page.getByText(/discard their pending changes.*plaintext/).waitFor()
  await page.getByRole('radio', { name: /Remove servers/ }).check()
  assert(await button('Confirm eject').isDisabled())
  await page.getByRole('checkbox').check()
  await button('Confirm eject').click()
  await page.getByText('Ejected 1 server').waitFor()
  await button('Back to overview').click()
  await go('Sync review')
  await page.getByText('Claude Code is up to date').waitFor()
  console.log('Relay passed policy, collision, sync, import, redaction and eject checks')
  assert.deepEqual(errors, [])
  console.log('Offline click-through passed with no external requests or console errors.')
} finally {
  await browser.close()
}
