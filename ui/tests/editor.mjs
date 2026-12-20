// Unix integration suite. Run with node ui/tests/editor.mjs <embedded agenthub>.
import { createServer } from 'node:http'
import { chromium } from 'playwright'
import { spawn, spawnSync } from 'node:child_process'
import { createInterface } from 'node:readline'
import { randomUUID } from 'node:crypto'
import {
  mkdtempSync,
  mkdirSync,
  writeFileSync,
  readFileSync,
  symlinkSync,
  existsSync,
  lstatSync,
  realpathSync,
  rmSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { resolve, dirname } from 'node:path'
import assert from 'node:assert/strict'

const binary = realpathSync(resolve(process.argv[2]))
const browser = await chromium.launch()
const config = '.config/agenthub/'
const hub = config + 'hub.toml',
  mcp = config + 'mcp.toml',
  secrets = 'data/secrets.json'
const header = 'schema_version=1\n'
const local = { command: 'example', env: { INPUT: randomUUID() } }
const cases = []
function scenario(title, run) {
  cases.push({ title, run })
}

async function fixture(run) {
  const home = realpathSync(mkdtempSync(tmpdir() + '/relay-'))
  const path = (name) => home + '/' + name
  const env = { HOME: home, PATH: path('bin') + ':/usr/bin:/bin', XDG_CONFIG_HOME: path('.config') }
  const args = ['--data-dir', path('data')]
  const write = (name, text, mode = 0o600) => {
    mkdirSync(dirname(path(name)), { recursive: true, mode: 0o700 })
    writeFileSync(path(name), text, { mode })
  }
  const read = (name) => (existsSync(path(name)) ? readFileSync(path(name), 'utf8') : '')
  const cli = (...cmd) => spawnSync(binary, [...args, ...cmd], { env, encoding: 'utf8' })
  const server = spawn(binary, [...args, 'ui', '--no-open'], {
    env,
    stdio: ['ignore', 'pipe', 'ignore'],
  })
  const page = await browser.newPage()
  page.setDefaultTimeout(4000)
  const button = (name) => page.getByRole('button', { name, exact: true })
  try {
    const lines = createInterface({ input: server.stdout })[Symbol.asyncIterator]()
    const url = (await lines.next()).value
    const code = (await lines.next()).value.split(' ').at(-1)
    const open = async (view) => {
      await page.goto(url)
      await page.getByLabel('One-time code').fill(code)
      await button('Connect').click()
      await page.locator('nav button').filter({ hasText: view }).click()
    }
    const api = async (route, body) =>
      page.evaluate(
        async ({ route, body }) => {
          const res = await fetch('/api/v1/' + route, {
            method: body ? 'POST' : 'GET',
            headers: {
              Authorization: 'Bearer ' + sessionStorage.getItem('agenthub.session'),
              'Content-Type': 'application/json',
              'X-AgentHub-CSRF': '1',
            },
            body: JSON.stringify(body),
          })
          return { status: res.status, body: res.ok ? await res.json() : null }
        },
        { route, body },
      )
    await run({ open, cli, api, read, write, path, page, button })
  } finally {
    await page.close()
    server.kill('SIGINT')
    rmSync(home, { recursive: true, force: true })
  }
}

function seed({ write, cli }, endpoint = 'https://a.invalid/mcp') {
  const old = randomUUID()
  write(hub, header + "enabled_harnesses=['claude']\n")
  write(
    mcp,
    header +
      "[servers.demo]\nurl='" +
      endpoint +
      "'\nsecret_headers={Authorization='secret://demo/API'}\n",
  )
  write(secrets, JSON.stringify({ 'secret://demo/API': old }))
  assert.equal(cli('sync').status, 0)
  return old
}
async function edit(f, endpoint = 'https://b.invalid/mcp') {
  await f.open('MCP')
  await f.page.locator('.choice select').first().selectOption('demo')
  await f.page.getByLabel('Endpoint URL').fill(endpoint)
}
scenario('BLOCK-001 applied endpoint A keeps its credential until sync to B', async (f) => {
  const endpoints = []
  try {
    for (let i = 0; i < 2; i++) {
      const server = createServer((req, res) => {
        res.writeHead(req.headers.authorization === expected[i] ? 204 : 403, {
          Connection: 'close',
        })
        res.end()
      })
      await new Promise((ready, reject) =>
        server.once('error', reject).listen(0, '127.0.0.1', ready),
      )
      endpoints.push({ server, url: 'http://127.0.0.1:' + server.address().port + '/mcp' })
    }
    const old = seed(f, endpoints[0].url),
      next = randomUUID()
    const expected = [old, next]
    const send = async (i, output) => {
      const res = await fetch(endpoints[i].url, {
        headers: JSON.parse(output.stdout),
        redirect: 'error',
      })
      assert.equal(res.status, 204)
    }
    const helper = () =>
      JSON.parse(f.read('.claude.json')).mcpServers.demo.headersHelper.match(/[0-9a-f]{64}/)[0]
    const invoke = (digest) =>
      f.cli('mcp-headers', 'demo', '--harness', 'claude', '--binding', digest)
    const a = helper()
    await send(0, invoke(a))
    await edit(f, endpoints[1].url)
    await f.page.getByLabel('New value').fill(next)
    await f.button('Save changes').click()
    await f.page.getByText('Server saved for the next sync.').waitFor()
    const before = invoke(a)
    await send(0, before)
    assert.ok(before.status === 0 && before.stdout.includes(old) && !before.stdout.includes(next))
    assert.equal(f.cli('sync').status, 0)
    const b = helper()
    assert.ok(a !== b && invoke(a).status !== 0 && invoke(b).stdout.includes(next))
    await send(1, invoke(b))
    assert.ok(JSON.parse(f.read(secrets))['secret://demo/API'] === old)
  } finally {
    for (const e of endpoints) e.server.close()
  }
})
for (const status of [409, 413])
  scenario('BLOCK-001 failed edit ' + status + ' leaves only the original key', async (f) => {
    seed(f)
    const before = f.read(secrets)
    await edit(f)
    if (status === 413) {
      await f.button('Add binding').click()
      await f.page.getByLabel('Header', { exact: true }).nth(1).fill('Other')
      await f.page.getByLabel('Secret key', { exact: true }).nth(1).fill('Other')
      await f.page.getByLabel('New value').nth(1).fill('x'.repeat(4100))
    } else {
      await f.page.route('**/api/v1/**', (route) => {
        const r = route.request()
        return (r.url().endsWith('/mcp') && r.method() === 'PUT') ||
          r.url().endsWith('/secrets?stage')
          ? route.fulfill({ status: 409 })
          : route.continue()
      })
    }
    await f.page.getByLabel('New value').first().fill(randomUUID())
    await f.button('Save changes').click()
    await f.page.locator('.actions [role=status]').waitFor()
    assert.ok(f.read(secrets) === before)
  })
for (const transport of ['HTTP', 'STDIO'])
  scenario('BLOCK-002 distinct defaults and duplicate replacements ' + transport, async (f) => {
    await f.open('MCP')
    await f.page.getByLabel('Server ID').fill('demo')
    if (transport === 'STDIO') {
      await f.button('STDIO').click()
      await f.page.getByLabel('Command', { exact: true }).fill('npx')
    } else await f.page.getByLabel('Endpoint URL').fill('https://b.invalid/mcp')
    for (let i = 0; i < 2; i++) await f.button('Add binding').click()
    const keys = f.page.getByLabel('Secret key', { exact: true })
    assert.ok((await keys.first().inputValue()) !== (await keys.last().inputValue()))
    await f.page
      .getByLabel(transport === 'HTTP' ? 'Header' : 'Variable', { exact: true })
      .last()
      .fill('Other')
    await keys.last().fill(await keys.first().inputValue())
    await f.page.getByLabel('New value').first().fill(randomUUID())
    assert.ok(await f.button('Add server').isEnabled())
    await f.page.getByLabel('New value').last().fill(randomUUID())
    assert.ok((await f.button('Add server').isDisabled()) && !f.read(secrets))
  })
scenario(
  'BLOCK-006 real policy and MCP edits preserve inherited and disabled targets',
  async (f) => {
    const rules = "harnesses=[\n'claude',\n'codex', # disabled\n]\nexclude=['antigravity'] # keep\n"
    f.write(hub, header + "enabled_harnesses=['claude']\n[skills.demo]\n" + rules)
    f.write(config + 'skills/demo/SKILL.md', 'demo')
    f.write(
      mcp,
      header +
        "[defaults]\nharnesses=['claude','codex']\n[servers.demo]\nurl='https://a.invalid/mcp'\nexclude=['antigravity'] # keep\n",
    )
    await f.open('Skills')
    await f.page.getByRole('switch').first().click()
    const req = f.page.waitForRequest((r) => r.method() === 'PATCH')
    await f.button('Save changes').click()
    await f.page.getByText('Saved for the next sync.').waitFor()
    assert.ok(!('harnesses' in (await req).postDataJSON()) && f.read(hub).includes(rules))
    await f.page.locator('nav button').filter({ hasText: 'MCP' }).click()
    await f.page.locator('.choice select').first().selectOption('demo')
    await f.page.getByLabel('Endpoint URL').fill('https://b.invalid/mcp')
    await f.button('Save changes').click()
    await f.page.getByText('Server saved for the next sync.').waitFor()
    assert.ok(
      f.read(mcp).includes("exclude=['antigravity'] # keep") &&
        f.read(mcp).split('harnesses').length === 2,
    )
  },
)
scenario('WARN-002 delayed response locks draft switching', async (f) => {
  seed(f)
  await edit(f)
  const gate = Promise.withResolvers()
  const started = Promise.withResolvers()
  await f.page.route('**/api/v1/mcp', async (route) => {
    if (route.request().method() === 'PUT') {
      started.resolve()
      await gate.promise
    }
    await route.continue()
  })
  await f.button('Save changes').click()
  await started.promise
  const blocked =
    (await f.page.locator('.choice select').first().isDisabled()) &&
    (await f.button('New server').isDisabled())
  gate.resolve()
  await f.page.getByText('Server saved for the next sync.').waitFor()
  assert.ok(blocked)
  // Wait for the overview refresh as well as the MCP response. A real
  // click auto-waits for the control to be actionable after the save.
  await f.button('New server').click()
  assert.equal(await f.page.getByLabel('Server ID').inputValue(), '')
})
async function discovery(f) {
  f.write('.claude.json', JSON.stringify({ mcpServers: { demo: local } }))
  f.write('.claude/skills/demo/SKILL.md', 'one')
  f.write('.agents/skills/demo/SKILL.md', 'two')
  symlinkSync(f.path('missing'), f.path('.claude/skills/stale'))
  await f.open('Overview')
  return async (cleanupOnly = false) => {
    const { body } = await f.api('adopt')
    const selection = {
      confirmed: true,
      cleanup: body.dangling,
      choices: cleanupOnly ? {} : { demo: 'agents' },
    }
    if (body.preview_id)
      Object.assign(selection, {
        preview_id: body.preview_id,
        servers: cleanupOnly ? [] : ['demo'],
        skills: cleanupOnly ? [] : ['demo'],
      })
    return selection
  }
}
for (const change of ['additional server', 'changed copy', 'changed credential', 'cleanup only'])
  scenario('BLOCK-005 ' + change, async (f) => {
    const preview = await discovery(f)
    const cleanup = change === 'cleanup only'
    const input = await preview(cleanup)
    if (change === 'additional server')
      f.write(
        '.claude.json',
        JSON.stringify({ mcpServers: { demo: local, later: { command: 'another' } } }),
      )
    if (change === 'changed copy') f.write('.agents/skills/demo/SKILL.md', 'new')
    if (change === 'changed credential')
      f.write(
        '.claude.json',
        JSON.stringify({
          mcpServers: { demo: { command: 'example', env: { INPUT: randomUUID() } } },
        }),
      )
    const before = f.read('.claude.json')
    const result = await f.api('adopt', input)
    assert.equal(result.status, cleanup ? 200 : 409)
    assert.ok(!f.read(secrets) && !f.read(mcp) && !f.read(hub) && f.read('.claude.json') === before)
    assert.ok(!!lstatSync(f.path('.claude/skills/stale'), { throwIfNoEntry: false }) !== cleanup)
  })
scenario('WARN-003 link repaired during version probe leaves adoption retryable', async (f) => {
  const preview = await discovery(f)
  f.write('bin/claude', '#!/bin/sh\nmkdir -p "$HOME/missing"\necho 3.0.0\n', 0o700)
  const result = await f.api('adopt', await preview())
  assert.ok(existsSync(f.path('missing')) && result.status >= 400)
  assert.ok(!f.read(secrets) && !f.read(mcp) && !f.read(hub))
  const input = await preview()
  assert.equal((await f.api('adopt', input)).status, 200)
  assert.ok(f.read(mcp).includes('demo') && !f.read('.claude.json').includes(local.env.INPUT))
})
scenario('BLOCK-005 UI skips unselected servers, credentials and skill copies', async (f) => {
  f.write(
    '.claude.json',
    JSON.stringify({ mcpServers: { keep: { command: 'example' }, skip: local } }),
  )
  for (const name of ['keep', 'skip']) f.write('.claude/skills/' + name + '/SKILL.md', 'example')
  await f.open('Import')
  for (const kind of ['server', 'skill'])
    await f.page.getByRole('checkbox', { name: 'Import ' + kind + ' skip' }).click()
  await f.page.getByRole('checkbox', { name: /Apply only/ }).click()
  await f.button('Confirm import').click()
  await f.page.getByText('Import complete').waitFor()
  assert.ok(!f.read(secrets) && !f.read(mcp).includes('skip') && f.read(mcp).includes('keep'))
  assert.ok(f.read(config + 'skills/keep/SKILL.md') && !f.read(config + 'skills/skip/SKILL.md'))
  assert.ok(f.read('.claude.json').includes(local.env.INPUT))
})
scenario('BLOCK-005 chosen copy changed during version probe', async (f) => {
  const preview = await discovery(f)
  f.write(
    'bin/claude',
    '#!/bin/sh\necho changed > "$HOME/.agents/skills/demo/SKILL.md"\necho 3.0.0\n',
    0o700,
  )
  const result = await f.api('adopt', await preview())
  assert.ok(result.status === 409 && !f.read(secrets) && !f.read(mcp) && !f.read(hub))
})
let failed = 0
for (const { title, run } of cases) {
  try {
    await fixture(run)
    console.log('PASS', title)
  } catch (e) {
    failed++
    console.log(
      'FAIL',
      title,
      e.name,
      e.stack
        .split('\n')
        .find((l) => l.includes('editor.mjs:'))
        ?.split(':')
        .slice(-2)
        .join(':'),
    )
  }
}
await browser.close()
console.log(cases.length - failed, 'passed', failed, 'failed')
if (failed) process.exitCode = 1
