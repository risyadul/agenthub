// Run on Unix with node ui/tests/lifecycle.mjs <embedded agenthub binary>.
import { chromium } from 'playwright'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from 'node:fs'
import { resolve } from 'node:path'
import { createInterface } from 'node:readline'
import { setTimeout as sleep } from 'node:timers/promises'
import assert from 'node:assert/strict'

async function check(browser, scenario) {
  const home = mkdtempSync('/tmp/relay-')
  const config = home + '/.config/agenthub'
  mkdirSync(config, { recursive: true })
  const valid = 'schema_version=1'
  const configure = (ok) => writeFileSync(config + '/hub.toml', ok ? valid : '[')
  writeFileSync(config + '/mcp.toml', valid)
  configure(scenario !== 'initial')
  const server = spawn(
    resolve(process.argv[2]),
    ['--data-dir', home + '/data', 'ui', '--no-open'],
    { env: { HOME: home, PATH: '/usr/bin:/bin' }, stdio: ['ignore', 'pipe', 'inherit'] },
  )
  const exited = once(server, 'exit')
  const ctx = await browser.newContext()
  let lock
  try {
    const lines = createInterface({ input: server.stdout })[Symbol.asyncIterator]()
    const url = (await lines.next()).value
    const code = (await lines.next()).value.split(' ').at(-1)
    const page = await ctx.newPage()
    page.setDefaultTimeout(6000)
    const beats = new Set(),
      statuses = []
    ctx.on('request', (req) => {
      if (req.url().endsWith('/heartbeat')) beats.add(req.postDataJSON().tab_id)
    })
    page.on('response', (r) => {
      if (r.url().endsWith('/overview')) statuses.push(r.status())
    })
    // Chromium can detach the outgoing frame before Playwright observes
    // keepalive requests. Record the close ID synchronously at dispatch.
    await page.addInitScript(() => {
      const send = window.fetch
      window.fetch = (path, init) => {
        if (path === '/api/v1/auth/close') {
          sessionStorage.setItem('closed-tab', JSON.parse(init.body).tab_id)
        }
        return send(path, init)
      }
    })
    await page.route(url + 'closed', (route) =>
      route.fulfill({ contentType: 'text/html', body: '<title>Closed</title>' }),
    )
    await page.goto(url)
    await page.getByLabel('One-time code').fill(code)
    await page.getByRole('button', { name: 'Connect', exact: true }).click()
    const refresh = page.getByRole('button', { name: 'Refresh' })
    const retry = page.getByRole('button', { name: 'Retry' })
    if (scenario === 'initial') await retry.waitFor()
    else {
      await refresh.waitFor()
      if (scenario === 'retry') {
        configure(false)
        await refresh.click()
        await retry.waitFor()
        configure(true)
        await retry.click()
        await refresh.waitFor()
      } else {
        lock = spawn('python3', [
          '-c',
          `import fcntl,sys
with open(sys.argv[1], 'r+') as f:
    fcntl.flock(f, fcntl.LOCK_EX)
    print('held',flush=True)
    sys.stdin.read()`,
          home + '/data/process.lock',
        ])
        await once(lock.stdout, 'data')
        await refresh.click()
        await retry.waitFor({ timeout: 1500 }).catch(() => {})
      }
    }
    await sleep(150)
    const start = Date.now()
    const timer = setTimeout(() => server.kill('SIGKILL'), 35500)
    await page.goto(url + 'closed')
    const closed = await page.evaluate(() => sessionStorage.getItem('closed-tab'))
    const [status] = await exited
    clearTimeout(timer)
    const ms = Date.now() - start
    console.log(
      scenario === 'busy' ? 'WARN-001' : 'BLOCK-004',
      scenario,
      'overview statuses',
      statuses,
      'tab IDs',
      beats.size,
      'close IDs',
      Number(!!closed),
      'exit',
      status,
      'elapsed ms',
      ms,
    )
    if (lock) assert.equal(lock.exitCode, null)
    assert.deepEqual(
      statuses,
      { initial: [409], retry: [200, 409, 200], busy: [200, 503] }[scenario],
    )
    assert.equal(beats.size, 1)
    assert.ok(beats.has(closed))
    assert.equal(status, 0)
    assert(ms >= 29800 && ms < 35500)
  } finally {
    lock?.stdin.end()
    if (server.exitCode === null) server.kill('SIGKILL')
    await ctx.close()
    rmSync(home, { recursive: true, force: true })
  }
}
const browser = await chromium.launch({ headless: true })
try {
  const results = await Promise.allSettled(
    ['initial', 'retry', 'busy'].map((caseName) => check(browser, caseName)),
  )
  for (const result of results)
    if (result.status === 'rejected') {
      console.error(result.reason.message)
      process.exitCode = 1
    }
} finally {
  await browser.close()
}
