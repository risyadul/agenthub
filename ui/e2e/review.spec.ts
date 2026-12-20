// Isolated real-server regressions. Keep all child output, session material
// and assertion values out of the test reporter.
import { test } from 'node:test'
import { spawn, spawnSync } from 'node:child_process'
import { createInterface } from 'node:readline'
import { createHash, randomUUID } from 'node:crypto'
import {
  mkdtempSync,
  realpathSync,
  mkdirSync,
  writeFileSync,
  readFileSync,
  rmSync,
  symlinkSync,
  lstatSync,
  readdirSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, resolve } from 'node:path'
import { chromium } from 'playwright'
import type { Review } from '../src/api/generated.ts'

const root = resolve(import.meta.dirname, '../..')
const win = process.platform === 'win32'
const binary = resolve(process.argv[2] ?? root + '/target/release/agenthub' + (win ? '.exe' : ''))
const shots = root + '/target/pr14-screenshots/'
const check = (ok: unknown, message: string) => {
  if (!ok) throw Error(message)
}
const temp = () => realpathSync(mkdtempSync(resolve(tmpdir(), 'relay-review-')))
const read = (path: string) => readFileSync(path, 'utf8')
const json = (path: string) => JSON.parse(read(path))
function write(path: string, text: string) {
  mkdirSync(dirname(path), { recursive: true, mode: 0o700 })
  writeFileSync(path, text, { mode: 0o600 })
}
function fingerprint(path: string): string {
  const stat = lstatSync(path)
  return [
    path,
    stat.mtimeMs,
    stat.mode,
    stat.isDirectory()
      ? readdirSync(path)
          .sort()
          .map((n) => fingerprint(path + '/' + n))
          .join('')
      : '',
  ].join('|')
}
const all = ['claude', 'codex', 'antigravity']
const single = (id: string, cmd = id) => `[servers.${id}]\ncommand='${cmd}'\n`
async function fixture() {
  const home = temp()
  const env = {
    HOME: home,
    USERPROFILE: home,
    APPDATA: resolve(home, 'APPDATA'),
    LOCALAPPDATA: resolve(home, 'LOCALAPPDATA'),
    PATH: resolve(home, 'bin'),
  }
  const config = home + (win ? '/APPDATA/agenthub/config/' : '/.config/agenthub/')
  const data = resolve(home, 'data')
  const file = home + '/.claude.json',
    codex = home + '/.codex/config.toml',
    agy = home + '/.gemini/config/mcp_config.json'
  const state = data + '/state.json',
    applied = data + '/applied-mcp.json'
  const flags = ['--data-dir', data]
  const canary = randomUUID()
  function cli(...args: string[]) {
    const run = spawnSync(binary, [...flags, ...args], { env, input: canary })
    check(run.status === 0, 'fixture CLI ' + args[0])
  }
  cli('init')
  const configure = (body: string, targets = ['claude']) => {
    write(config + 'hub.toml', 'schema_version=1\nenabled_harnesses=' + JSON.stringify(targets))
    write(config + 'mcp.toml', 'schema_version=1\n' + body)
  }
  // Create harness files with the current user's SID, including elevated CI.
  configure(single('seed'), all)
  cli('sync')
  configure('', all)
  cli('sync')
  const proc = spawn(binary, [...flags, 'ui', '--no-open'], {
    env,
    stdio: ['ignore', 'pipe', 'ignore'],
  })
  const lines = createInterface({ input: proc.stdout })[Symbol.asyncIterator]()
  const url = (await lines.next()).value!
  const code = (await lines.next()).value!.split(' ').at(-1)!
  const auth = async (nonce: string) => {
    const r = await fetch(url + 'api/v1/auth/exchange', {
      method: 'POST',
      headers: { Origin: new URL(url).origin, 'Content-Type': 'application/json' },
      body: JSON.stringify({ nonce }),
    })
    check(r.ok, 'session exchange')
    return (await r.json()).session_token as string
  }
  const token = await auth(code)
  function ticket() {
    const result = spawnSync(binary, [...flags, 'ui', '--no-open'], { env })
    check(!result.status, 'additional client')
    return result.stdout.toString().trim().split(' ').at(-1)!
  }
  const post = async (
    path: string,
    body: object = {},
    status = 200,
    bearer = token,
  ): Promise<Review> => {
    const r = await fetch(url + 'api/v1/' + path, {
      method: 'POST',
      headers: {
        Origin: new URL(url).origin,
        'Content-Type': 'application/json',
        Authorization: 'Bearer ' + bearer,
        'X-AgentHub-CSRF': '1',
      },
      body: JSON.stringify(body),
    })
    const text = await r.text()
    check(!text.includes(canary.slice(0, 12)), 'response leak')
    check(r.status === status, path + ' expected ' + status + ' got ' + r.status)
    return r.ok ? JSON.parse(text) : (undefined as never)
  }
  async function browser() {
    const b = await chromium.launch()
    const page = await b.newPage({ reducedMotion: 'reduce' })
    page.setDefaultTimeout(5000)
    await page.goto(url)
    await page.locator('#code').fill(ticket())
    await page.keyboard.press('Enter')
    await page.locator('.banner').waitFor()
    return { page, b }
  }
  const sync = async (body: object = {}) => {
    const { revision } = await post('sync/preview', body)
    return post('sync/apply', { ...body, revision, confirmed: true })
  }
  const eject = async (body: object = {}) => {
    const preview = await post('eject', { ...body, dry_run: true })
    await post('eject', { ...body, revision: preview.revision, dry_run: false, confirmed: true })
    return preview
  }
  return {
    home,
    config,
    file,
    codex,
    agy,
    state,
    applied,
    data,
    cli,
    configure,
    post,
    browser,
    sync,
    eject,
    canary,
    second: () => auth(ticket()),
    close() {
      proc.kill()
      rmSync(home, { recursive: true, force: true, maxRetries: 4 })
    },
  }
}
function regression(name: string, run: (f: Awaited<ReturnType<typeof fixture>>) => Promise<void>) {
  test(name, async () => {
    const f = await fixture()
    try {
      await run(f)
    } catch (e) {
      if (
        e instanceof Error &&
        e.name === 'Error' &&
        !e.message.includes('\n') &&
        !e.message.includes(f.canary)
      )
        throw e
      throw Error(
        'Unexpected fixture or browser failure at ' +
          (e instanceof Error ? e.stack?.match(/review.spec.ts:\d+/)?.[0] : 'unknown'),
      )
    } finally {
      f.close()
    }
  })
}

for (const server of ['guide', 'docs', undefined])
  regression('alias isolation ' + (server ?? 'all'), async (f) => {
    const { configure, cli, file, codex, state, applied } = f
    write(file, JSON.stringify({ mcpServers: { docs: { command: 'other' } } }))
    configure(
      single('docs') +
        "harnesses=['claude']\nsecret_env={KEY='secret://docs/ONE'}\n" +
        single('guide') +
        "harnesses=['codex']\nsecret_env={KEY='secret://guide/TWO'}",
      all.slice(0, 2),
    )
    cli('sync', '--collision', 'docs=rename:guide')
    if (!server) {
      cli('eject', '--all', '--secrets', 'omit')
      check(
        !read(codex).includes('run-mcp') && !read(file).includes('run-mcp'),
        'CLI all missed an alias',
      )
      cli('rollback')
      cli('rollback')
    }
    const path = server === 'docs' ? codex : file
    const prior = read(path),
      ledger = json(state),
      snapshot = json(applied)
    const review = await f.eject({ server, secrets_policy: 'omit' })
    check(review.harnesses.length === (server ? 1 : 2), 'wrong harness count')
    if (server) {
      const id = server === 'docs' ? 'codex' : 'claude'
      const target = Object.keys(ledger.targets).find((k) => ledger.targets[k].harness === id)!
      check(read(path) === prior, 'unselected file changed')
      check(
        JSON.stringify(ledger.targets[target]) === JSON.stringify(json(state).targets[target]),
        'unselected ownership changed',
      )
      check(
        JSON.stringify(snapshot.harnesses[id]) === JSON.stringify(json(applied).harnesses[id]),
        'unselected snapshot changed',
      )
    } else
      check(
        !read(codex).includes('run-mcp') && !read(file).includes('run-mcp'),
        'all did not detach',
      )
  })
for (const op of ['sync', 'eject'])
  regression('two clients reject stale ' + op, async (f) => {
    f.configure(single('first'))
    f.cli('sync')
    const second = await f.second()
    const options = { secrets_policy: 'materialize-plaintext' }
    const preview =
      op === 'sync'
        ? await f.post('sync/preview')
        : await f.post('eject', { dry_run: true, ...options })
    f.cli('secret', 'set', 'later/KEY')
    f.configure(single('first') + single('later') + "secret_env={KEY='secret://later/KEY'}")
    if (op === 'eject') {
      const p = await f.post('sync/preview', {}, 200, second)
      await f.post('sync/apply', { confirmed: true, revision: p.revision }, 200, second)
    } else await f.post('sync/preview', {}, 200, second)
    const before = fingerprint(f.home)
    const body = op === 'sync' ? {} : { dry_run: false, confirm_plaintext: true, ...options }
    await f.post(
      op === 'sync' ? 'sync/apply' : 'eject',
      { ...body, confirmed: true, revision: preview.revision },
      409,
    )
    check(
      before === fingerprint(f.home) && !read(f.file).includes(f.canary),
      'stale confirmation wrote files',
    )
  })
regression('live drift and independent overlapping inverses', async (f) => {
  const apply = (body: string) => {
    f.configure(body)
    f.cli('sync')
    return json(f.state).active.at(-1)
  }
  const a = apply(single('docs'))
  const b = apply(single('docs') + single('guide'))
  const c = apply(single('docs', 'updated') + single('guide'))
  const ids = async () => (await f.post('sync/preview')).rollback.map((t) => t.id)
  const order = await ids()
  check(order[0] === c && order[1] === b && !order.includes(a), 'overlap filtering')
  write(f.file, read(f.file).replace('updated', 'external'))
  check(!(await ids()).includes(c) && (await ids()).includes(b), 'live drift still offered')
})
regression('changed detached entries and required absences', async (f) => {
  f.configure(single('docs'))
  f.cli('sync')
  f.cli('eject', '--all')
  const tx = json(f.state).active.at(-1)
  write(f.file, JSON.stringify({ mcpServers: { docs: { command: 'changed' } } }))
  check(
    !(await f.post('sync/preview')).rollback.some((t) => t.id === tx),
    'detached drift still offered',
  )
})
regression('masked selectors never submit a display label', async (f) => {
  const names = ['a'.repeat(24), 'b'.repeat(24)]
  f.configure(names.map((n) => single(n, 'runner')).join(''))
  write(f.file, JSON.stringify({ mcpServers: { [names[0]]: { command: 'old' } } }))
  const plan = await f.post('sync/preview')
  const label = plan.harnesses[0].collisions[0]
  const handle = plan.handles?.[label]
  check(
    handle && !names.some((n) => JSON.stringify(plan).includes(n)),
    'masked collision lacks opaque handle',
  )
  await f.sync({ resolutions: [{ harness: 'claude', server: handle, resolution: 'takeover' }] })
  const inventory = await f.post('eject', { dry_run: true })
  check(
    inventory.servers.length === 2 && !names.some((n) => JSON.stringify(inventory).includes(n)),
    'masked inventory collapsed',
  )
  for (const name of inventory.servers) {
    const server = inventory.handles?.[name]
    check(server, 'missing masked selector')
    await f.eject({ server })
  }
  check(!(await f.post('eject', { dry_run: true })).servers.length, 'both masked scopes detached')
})
if (!win)
  regression('external symlink refused and migration accepted', async (f) => {
    f.configure(single('docs'))
    const external = temp()
    try {
      write(external + '/target', '{}')
      write(external + '/other', 'untouched')
      rmSync(f.file)
      symlinkSync(external + '/target', f.file)
      const before = fingerprint(external)
      await f.post('sync/preview', {}, 422)
      await f.post('sync/apply', { confirmed: true, revision: 'invalid' }, 422)
      check(fingerprint(external) === before, 'external write')
      rmSync(f.file)
      f.configure(single('docs'), ['antigravity'])
      const legacy = f.home + '/.gemini/antigravity/mcp_config.json'
      mkdirSync(dirname(legacy), { recursive: true })
      symlinkSync(f.agy, legacy)
      await f.sync()
      check(
        lstatSync(legacy).isSymbolicLink() && read(f.agy).includes('docs'),
        'migration link changed',
      )
    } finally {
      rmSync(external, { recursive: true, force: true })
    }
  })
regression('legacy retained Claude URL does not block independent sync', async (f) => {
  f.configure("[servers.github]\nurl='http://mcp-service:8080/mcp'")
  f.cli('sync')
  const state = json(f.state),
    tx = state.active.at(-1)
  const path = f.data + '/backups/' + tx + '.journal.json'
  const journal = json(path),
    file = journal.files[0]
  const entry = { type: 'http', url: 'http://mcp_service:8080/mcp' }
  delete file.before.harness
  delete file.after.harness
  file.edits.github.new = entry
  file.after.keys.github.sha256 = createHash('sha256').update(JSON.stringify(entry)).digest('hex')
  state.targets[file.path] = file.after
  write(file.path, JSON.stringify({ mcpServers: { github: entry } }))
  write(path, JSON.stringify(journal))
  write(f.state, JSON.stringify(state))
  f.configure(single('linear'), ['antigravity'])
  const plan = await f.post('sync/preview')
  check(!plan.rollback.some((t) => t.id === tx) && plan.notices.length > 0, 'legacy notice')
  await f.sync()
  check(read(f.agy).includes('linear'), 'independent sync failed')
  await f.post('sync/rollback', { confirmed: true, transaction_id: tx }, 422)
})
regression('72 decisions accepted and sync payload bounded', async (f) => {
  const names = Array.from({ length: 24 }, (_, i) => 'demo' + i)
  f.configure(names.map((n) => single(n)).join(''), all)
  for (const file of [f.file, f.agy])
    write(
      file,
      JSON.stringify({ mcpServers: Object.fromEntries(names.map((n) => [n, { command: 'old' }])) }),
    )
  write(f.codex, names.map((n) => '[mcp_servers.' + n + "]\ncommand='old'\n").join(''))
  const resolutions = all.flatMap((harness) =>
    names.map((server) => ({ server, harness, resolution: 'exclude' })),
  )
  const result = await f.sync({ resolutions })
  check(result.transactions.length === 3, 'batch incomplete')
  for (const path of ['sync/preview', 'sync/apply'])
    await f.post(path, { extra: 'x'.repeat(131072) }, 413)
})
regression('rollback consent resets when implicit or selected transaction changes', async (f) => {
  const native = {
    mcpServers: {
      one: { command: 'old', env: { KEY: f.canary } },
      two: { command: 'old', env: { KEY: f.canary } },
      other: { command: 'old' },
    },
  }
  write(f.file, JSON.stringify(native))
  f.configure(single('one'))
  f.cli('sync', '--collision', 'one=takeover')
  const a = json(f.state).active.at(-1)
  f.configure(single('one') + single('other'))
  const { page, b } = await f.browser()
  try {
    await page.locator('nav button').filter({ hasText: 'Sync' }).click()
    const plain = page.getByRole('checkbox', { name: /Restore plaintext/ })
    const opt = async () => {
      await plain.click()
      await page.getByRole('checkbox', { name: /I accept/ }).click()
    }
    await opt()
    f.configure(single('one') + single('two'))
    f.cli('sync', '--collision', 'two=takeover')
    f.configure(single('one') + single('two') + single('other'))
    const choose = page.locator('.collision select')
    const refresh = async (action: string) => {
      const done = page.waitForResponse((r) => r.url().endsWith('/sync/preview'))
      await choose.selectOption(action)
      await done
      await page.locator('main [role=status]').waitFor({ state: 'hidden' })
    }
    await refresh('exclude')
    check(!(await plain.isChecked()), 'implicit fallback inherited consent')
    await page.locator('.rollback select').selectOption(a)
    await opt()
    f.cli('rollback', '--tx', a)
    f.configure(single('two') + single('other'))
    await refresh('')
    check(!(await plain.isChecked()), 'removed transaction transferred consent')
  } finally {
    await b.close()
  }
})
regression('copied skills remain recoverable from Relay', async (f) => {
  write(f.config + 'skills/demo/SKILL.md', 'fixture')
  f.configure(single('docs'))
  f.cli('sync')
  await f.eject({ copy_skills: true })
  const dir = f.home + '/.claude/skills/demo'
  const before = fingerprint(dir)
  const preview = await f.post('sync/preview')
  check(preview.blocked && preview.rollback[0]?.target === 'skills', 'missing inverse')
  const { page, b } = await f.browser()
  try {
    await page.locator('nav button').filter({ hasText: 'Sync' }).click()
    const apply = page.getByRole('button', { name: 'Apply sync' })
    check(
      (await apply.isDisabled()) && fingerprint(dir) === before,
      'standalone copy not protected',
    )
    await page.getByRole('button', { name: 'Roll back transaction' }).click()
    await page.getByText('Rollback complete').waitFor()
    check(Object.keys(json(f.state).skills.links).length > 0, 'skill ownership not restored')
  } finally {
    await b.close()
  }
})
regression('blocked Codex binding retains alternatives and identifies the target', async (f) => {
  f.configure(single('bad') + "secret_env={KEY='env://DIFFERENT'}", ['codex'])
  f.cli('sync')
  const before = fingerprint(f.home)
  const p = await f.post('eject', { dry_run: true })
  check(p.blocked, 'expected blocked projection')
  await f.post('eject', { dry_run: false, confirmed: true, revision: p.revision }, 422)
  check(fingerprint(f.home) === before, 'unsupported write mutated files')
  const { page, b } = await f.browser()
  try {
    await page.locator('nav button').filter({ hasText: 'Eject' }).click()
    const dialog = page.getByRole('dialog')
    await dialog.getByText(/cannot represent/).waitFor()
    check(
      (await dialog.getByRole('checkbox').isDisabled()) &&
        (await dialog.getByRole('button', { name: 'Confirm eject' }).isDisabled()),
      'confirmation not blocked',
    )
    const identified = (await dialog.locator('aside').innerText()).includes('Codex')
    const prefix = process.env.RELAY_BEFORE ? 'before-' : ''
    for (const theme of ['light', 'dark']) {
      if (theme === 'dark')
        await page.evaluate(() => document.documentElement.classList.add('dark'))
      for (const width of [1440, 390]) {
        await page.setViewportSize({ width, height: width === 390 ? 1250 : 1000 })
        await page.screenshot({ path: shots + prefix + 'Blocked-' + width + '-' + theme + '.png' })
      }
    }
    await dialog.getByRole('radio', { name: /Remove servers/ }).check()
    await dialog.locator('.patch').first().waitFor()
    await dialog.getByRole('checkbox').click()
    await dialog.getByRole('button', { name: 'Confirm eject' }).click()
    await dialog.getByText('Eject complete').waitFor()
    check(!read(f.codex).includes('mcp_servers.bad'), 'omit did not remove entry')
    check(identified, 'blocked notice does not identify Codex')
  } finally {
    await b.close()
  }
})

regression('rollback refuses a recreated omitted entry', async (f) => {
  f.configure(single('vault') + "secret_env={KEY='env://KEY'}")
  f.cli('sync')
  f.cli('eject', '--all', '--secrets', 'omit')
  const tx = json(f.state).active.at(-1)
  check(
    (await f.post('sync/preview')).rollback.some((t) => t.id === tx),
    'omission rollback unavailable',
  )
  write(f.file, JSON.stringify({ mcpServers: { Vault: { command: 'outside' } } }))
  check(!(await f.post('sync/preview')).rollback.some((t) => t.id === tx), 'absence not enforced')
})
regression('decisions and skill changes invalidate a revision', async (f) => {
  write(f.file, JSON.stringify({ mcpServers: { docs: { command: 'old' } } }))
  f.configure(single('docs'))
  const skill = f.config + 'skills/review/SKILL.md'
  write(skill, 'alpha')
  const decision = (resolution: string) => ({
    resolutions: [{ harness: 'claude', server: 'docs', resolution }],
  })
  const { revision } = await f.post('sync/preview', decision('exclude'))
  const before = fingerprint(f.home)
  await f.post('sync/apply', { confirmed: true, revision, ...decision('takeover') }, 409)
  check(fingerprint(f.home) === before, 'changed decision committed')
  write(skill, 'beta')
  const edited = fingerprint(f.home)
  await f.post('sync/apply', { confirmed: true, revision, ...decision('exclude') }, 409)
  check(fingerprint(f.home) === edited, 'changed skill committed')
  await f.sync(decision('exclude'))
  const plan = await f.post('eject', { dry_run: true, copy_skills: true })
  await f.post(
    'eject',
    { dry_run: false, confirmed: true, revision: plan.revision, copy_skills: false },
    409,
  )
  write(skill, 'gamma')
  const copy = fingerprint(f.home)
  await f.post(
    'eject',
    { dry_run: false, confirmed: true, revision: plan.revision, copy_skills: true },
    409,
  )
  check(fingerprint(f.home) === copy, 'unreviewed skill detached')
})
