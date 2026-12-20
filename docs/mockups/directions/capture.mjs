import { URLSearchParams } from 'node:url'
import console from 'node:console'
import { preview } from 'vite'
import { chromium } from 'playwright'
import { AxeBuilder } from '@axe-core/playwright'
import assert from 'node:assert/strict'

const browser = await chromium.launch({ headless: true, args: ['--disable-gpu'] })
const server = await preview({ preview: { host: '127.0.0.1', port: 0, open: false } })
const url = server.resolvedUrls.local[0]
const errors = []
let checked = 0
let minimumContrast = Infinity
async function borderContrast(button) {
  return button.evaluate((el) => {
    const luminance = (rgb) => {
      const [r, g, b] = rgb.match(/\d+/g).map((part) => {
        const c = Number(part) / 255
        return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4
      })
      return r * 0.2126 + g * 0.7152 + b * 0.0722
    }
    const style = globalThis.getComputedStyle(el)
    const border = luminance(style.borderTopColor)
    let parent = el.parentElement
    while (parent && globalThis.getComputedStyle(parent).backgroundColor === 'rgba(0, 0, 0, 0)')
      parent = parent.parentElement
    const backgrounds = [style.backgroundColor, globalThis.getComputedStyle(parent).backgroundColor]
    return Math.min(
      ...backgrounds.map((bg) => {
        const fill = luminance(bg)
        return (Math.max(border, fill) + 0.05) / (Math.min(border, fill) + 0.05)
      }),
    )
  })
}
try {
  const context = await browser.newContext({ reducedMotion: 'reduce' })
  const page = await context.newPage()
  page.setDefaultTimeout(15000)
  page.on('pageerror', (error) => {
    console.log(error)
    errors.push(error.message)
  })
  const states = {
    'add-stdio': async () => {
      await page.getByRole('button', { name: 'STDIO' }).click()
      await page.getByLabel('Command', { exact: true }).fill('npx')
      await page.getByLabel('Arguments').fill('-y @harbor/mcp')
    },
    'add-plugin': async () => {
      await states['add-stdio']()
      await page.getByLabel('Arguments').fill('-y @lens/mcp')
    },
    'sync-takeover': async () =>
      page.getByLabel('Resolve atlas-db conflict').selectOption('takeover'),
    'sync-restart': async () => {
      await states['sync-takeover']()
      await page.getByRole('button', { name: /Apply sync/ }).click()
      await page.getByText('Restart to load server changes').waitFor()
    },
    'eject-plaintext': async () => page.getByRole('radio', { name: /Write plaintext/ }).check(),
    'import-drift': async () => page.getByLabel('Adopt archive-notes').check(),
    'skills-external': async () => page.getByRole('button', { name: 'inspect-layers' }).click(),
    'skills-warnings': async () => {
      await page.getByRole('switch', { name: 'Hide from slash menu' }).click()
      await page.getByRole('checkbox', { name: 'Include Antigravity' }).check()
    },
  }
  for (const direction of ['relay', 'folio', 'matrix']) {
    const screens =
      direction === 'relay'
        ? ['overview', 'add', 'skills', 'sync', 'import', 'eject', ...Object.keys(states)]
        : ['overview', 'add']
    for (const width of [1440, 768, 390])
      for (const view of screens)
        for (const theme of ['light', 'dark']) {
          const [screen] = view.split('-')
          const id = [direction, view, width === 1440 ? null : width, theme]
            .filter(Boolean)
            .join('-')
          await page.setViewportSize({
            width,
            height: screen === 'eject' && width !== 1440 ? (width === 390 ? 1750 : 1430) : 900,
          })
          await page.goto(url + '?' + new URLSearchParams({ direction, screen, theme }))
          await page.locator('h1').waitFor()
          if (screen === 'eject') await page.getByRole('dialog').waitFor()
          if (states[view]) await states[view]()
          await page.mouse.move(0, 0)
          await page.evaluate(() => globalThis.document.fonts.ready)
          checked++
          const overflow = await page.evaluate(() =>
            Array.from(globalThis.document.querySelectorAll('body *'))
              .filter(
                (el) =>
                  el.clientWidth > 0 &&
                  el.scrollWidth > el.clientWidth + 2 &&
                  !el.closest('svg,.sr-only'),
              )
              .map((el) => el.tagName + '.' + el.classList[0]),
          )
          if (overflow.length) {
            console.log(id, overflow)
            errors.push([id, overflow])
          }
          if (
            width === 1440 ||
            (direction === 'relay'
              ? !states[view]
              : width === 768 && screen === 'overview' && theme === 'light')
          ) {
            await page.screenshot({ path: 'screenshots/' + id + '.png', fullPage: true })
          }
          if (direction === 'relay' && width === 1440 && !states[view]) {
            const scope = screen === 'eject' ? page.getByRole('dialog') : page.getByRole('main')
            for (const control of await scope.locator('.secondary').all()) {
              const rest = await borderContrast(control)
              await control.hover()
              minimumContrast = Math.min(minimumContrast, rest, await borderContrast(control))
              await page.mouse.move(0, 0)
            }
          }
          {
            const result = await new AxeBuilder({ page })
              .withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa'])
              .analyze()
            for (const v of result.violations) {
              console.log(id, v.id, v.nodes[0].target)
              errors.push([id, v.id, v.nodes.slice(0, 3).map((n) => [n.target, n.failureSummary])])
            }
          }
        }
    await page.setViewportSize({ width: 1440, height: 900 })
    await page.goto(url + '?' + new URLSearchParams({ direction, screen: 'add', theme: 'dark' }))
    const click = (name) => page.getByRole('button', { name, exact: true }).click()
    await click('Cancel')
    if (direction === 'matrix') {
      const search = page.getByRole('searchbox')
      await search.fill('no matches')
      await page.getByText('No matches.', { exact: false }).waitFor()
      await search.clear()
    }
    await click('Review changes')
    if (direction === 'relay') {
      await page.getByRole('navigation').getByRole('button', { name: 'Overview' }).click()
      await page.locator('.banner').waitFor()
    } else await page.keyboard.press('Escape')
    await page.getByRole('main').getByRole('button', { name: 'Add MCP server' }).click()
    const third = page.getByRole('checkbox', { name: /Antigravity/ })
    assert(await third.isDisabled())
    const id = page.getByLabel('Server ID')
    await id.fill('ATLAS-DB')
    assert(await page.getByRole('button', { name: 'Save server' }).isDisabled())
    await id.fill('harbor-api')
    const auth = page.getByRole('checkbox', { name: 'Use secret' })
    await auth.uncheck()
    assert(await third.isEnabled())
    await auth.check()
    await click('STDIO')
    await third.check()
    await click('Streamable HTTP')
    assert(!(await third.isChecked()))
    await page.getByLabel('Secret value').fill('demo-only')
    await click('Save server')
    if (direction === 'relay') await page.locator('.file-title').getByText('harbor-api').waitFor()
    else await page.getByRole('dialog').getByText('harbor-api').waitFor()
    assert(!(await page.content()).includes('demo-only'))
    await page.keyboard.press('Escape')
    await click('Use light mode')
    console.log(direction, 'checked')
  }
  for (const error of errors) console.log(JSON.stringify(error))
  console.log(
    checked,
    'axe and overflow checks. Minimum Relay secondary border contrast',
    minimumContrast.toFixed(2),
  )
  assert(minimumContrast >= 3 && Number.isFinite(minimumContrast))
  assert.equal(errors.length, 0)
} finally {
  await browser.close()
  await server.close()
}
