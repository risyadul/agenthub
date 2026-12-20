import { useRef, useState } from 'react'
import { Globe, KeyRound, Plus, ShieldCheck, SquareTerminal, Waypoints, X } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import { labels } from '../inventory'
import { api } from '../api/client'
import { identifier, sensitiveArgument } from '../lib/stdio'
import { failure, HarnessName, ids, toggle, useInventory, type Props } from './shared'

type Binding = { key: string; uri: string }
type Connection = {
  transport: 'http' | 'stdio'
  auth: 'oauth' | null
  command?: string
  args?: string[]
  url?: string
  bindings: Binding[]
}
type Server = {
  id: string
  editable: boolean
  revision: string | null
  connection: Connection | null
  harnesses: string[]
  effective: { id: string; state: string; alias: string | null; connection: Connection | null }[]
}
type Inventory = { enabled: string[]; servers: Server[] }
const blank: Connection = { transport: 'http', auth: null, url: '', bindings: [] }
const skip = 'SKIPPED_NO_HEADERS_HELPER'
const plugin = 'COVERED_BY_PLUGIN'

export function McpView({ refresh }: Props) {
  const { data, loading, set } = useInventory<Inventory>('mcp')
  const [busy, lock] = useState(false)
  const [selected, select] = useState('')
  const [revision, reset] = useState(0)
  const [message, notify] = useState('')
  if (!data) return loading
  const current = data.servers.find((s) => s.id === selected)
  function open(id: string) {
    select(id)
    reset((n) => n + 1)
    notify('')
  }
  async function reload(id: string) {
    const inventory = await api<Inventory>('mcp')
    await refresh()
    set(inventory)
    open(id)
    notify(
      id
        ? 'Server saved for the next sync.'
        : 'Server removed from mcp.toml. Stored credentials are unchanged.',
    )
  }
  return (
    <div className="stack">
      <div className="between flex-wrap">
        <label className="choice">
          Server
          <select disabled={busy} value={selected} onChange={(e) => open(e.target.value)}>
            <option value="">Add a server</option>
            {data.servers.map((server, i) => (
              <option key={i} value={server.id}>
                {server.id}
              </option>
            ))}
          </select>
        </label>
        <Button className="secondary" disabled={busy} onClick={() => open('')}>
          <Plus />
          New server
        </Button>
      </div>
      {message && <p role="status">{message}</p>}
      {current && !current.editable ? (
        <section className="panel box">
          <h2>{current.id}</h2>
          <p>
            This server has custom settings or redacted fields. Edit it directly in mcp.toml to
            preserve the individual configurations.
          </p>
          {current.effective.map((e) => (
            <div key={e.id} className="stack">
              <HarnessName id={e.id} />
              <code>
                {e.alias} · {e.connection?.transport} · {e.state}
              </code>
              {e.connection?.bindings.map((b) => (
                <code key={b.key}>
                  {b.key} → {b.uri}
                </code>
              ))}
            </div>
          ))}
        </section>
      ) : (
        <Editor
          key={revision}
          busy={busy}
          lock={lock}
          current={current}
          inventory={data}
          reload={reload}
          cancel={() => open('')}
        />
      )}
    </div>
  )
}

function Editor({
  busy,
  lock,
  current,
  inventory,
  reload,
  cancel,
}: {
  busy: boolean
  lock: (value: boolean) => void
  current?: Server
  inventory: Inventory
  reload: (id: string) => Promise<void>
  cancel: () => void
}) {
  const [id, name] = useState(current?.id ?? '')
  const [fields, edit] = useState(current?.connection ?? blank)
  const [harnesses, target] = useState(current?.harnesses ?? inventory.enabled)
  const [checked, check] = useState<{ key: string; row: Server }>()
  const [message, notify] = useState('')
  const [filled, markFilled] = useState<number[]>([])
  const form = useRef<HTMLFormElement>(null)
  const { transport, auth, bindings, url, command, args = [] } = fields
  const http = transport === 'http'
  const conflict = inventory.servers.some(
    (s) => s !== current && s.id.toLowerCase() === id.toLowerCase(),
  )
  const unsafe = !http && [command ?? '', ...args].some(sensitiveArgument)
  const validEndpoint = http ? /^https?:\/\/[^@?#\s]+$/.test(url ?? '') : command?.trim() && !unsafe
  const validBindings = bindings.every(
    ({ key, uri }, i) =>
      identifier.test(key) &&
      bindings.findIndex((b) => b.key.toLowerCase() === key.toLowerCase()) === i &&
      /^(secret:\/\/[a-z0-9_-]{1,64}\/[a-z0-9_-]{1,64}|env:\/\/[a-z_][a-z0-9_]*)$/i.test(uri),
  )
  const replacing = filled.map((i) => bindings[i].uri)
  const duplicate = new Set(replacing).size !== replacing.length
  const valid =
    !duplicate &&
    identifier.test(id) &&
    !conflict &&
    validEndpoint &&
    validBindings &&
    harnesses.length > 0
  const baseline = current?.connection
  const switched = baseline?.transport !== fields.transport
  const changes = Object.fromEntries(
    Object.entries(fields).filter(
      ([field, value]) =>
        switched || JSON.stringify(value) !== JSON.stringify(baseline?.[field as keyof Connection]),
    ),
  )
  const targetsChanged =
    !current ||
    harnesses.length !== current.harnesses.length ||
    harnesses.some((h) => !current.harnesses.includes(h))
  // Preview and commit both use the revision loaded when the draft opened.
  // Never refresh the precondition from an intervening preview.
  const payload = {
    id,
    ...(current && { revision: current.revision }),
    ...changes,
    ...(targetsChanged && { harnesses }),
  }
  const method = current ? 'PUT' : 'POST'
  const key = JSON.stringify({ id, ...fields, harnesses })
  const effective =
    checked?.key === key
      ? checked.row
      : key ===
          JSON.stringify({ id: current?.id, ...current?.connection, harnesses: current?.harnesses })
        ? current
        : undefined
  const status = (h: string) =>
    !inventory.enabled.includes(h)
      ? 'disabled'
      : !harnesses.includes(h)
        ? 'off'
        : h === 'antigravity' && http && bindings.length
          ? skip
          : (effective?.effective.find((e) => e.id === h)?.state ?? 'selected')
  const usable = !!current || ids.some((h) => ['selected', 'active'].includes(status(h)))
  function addBinding() {
    const base = http ? 'Authorization' : 'API_KEY'
    let key = base
    let index = 2
    while (
      bindings.some(
        (b) => b.key.toLowerCase() === key.toLowerCase() || b.uri === 'secret://' + id + '/' + key,
      )
    )
      key = base + '_' + index++
    edit({ ...fields, bindings: [...bindings, { key, uri: 'secret://' + id + '/' + key }] })
  }
  async function preview() {
    const result = await api<Inventory>('mcp?preview', method, payload)
    const row = result.servers.find((s) => s.id === id)
    if (!row) throw new Error()
    check({ key, row })
    return !!current || row.effective.some((e) => e.state === 'active')
  }
  async function action(fn: () => Promise<unknown>) {
    lock(true)
    notify('')
    try {
      await fn()
    } catch (e) {
      notify(failure(e))
    } finally {
      lock(false)
    }
  }
  function bind(i: number, next: Binding) {
    if (next.uri.startsWith('env://')) markFilled((old) => old.filter((index) => index !== i))
    edit({ ...fields, bindings: bindings.map((b, j) => (i === j ? next : b)) })
  }
  function clear(collect = false) {
    const passwords = form.current?.querySelectorAll<HTMLInputElement>('input[type=password]') ?? []
    const values = new Map<number, string>()
    for (const input of passwords) {
      if (collect && input.value) values.set(Number(input.dataset.index), input.value)
      input.value = ''
    }
    markFilled([])
    return values
  }
  return (
    <form
      className="editor"
      inert={busy}
      ref={form}
      onSubmit={(e) => {
        e.preventDefault()
        const values = clear(true)
        if (!valid || !usable || busy) return
        void action(async () => {
          try {
            if (!(await preview())) return
            if (values.size) {
              const replacements = Array.from(values, ([i, value]) => ({
                key: bindings[i].key,
                value,
              }))
              await api('secrets?stage', 'POST', {
                editor: payload,
                create: !current,
                replacements,
              })
            } else await api('mcp', method, payload)
            await reload(id)
          } finally {
            values.clear()
          }
        })
      }}
    >
      <div className="stack">
        <section className="panel box">
          <h2>
            <Waypoints />
            Connection
          </h2>
          <label>
            Server ID
            <Input
              required
              maxLength={64}
              readOnly={!!current}
              value={id}
              placeholder="project-docs"
              onChange={(e) => {
                const next = e.target.value
                name(next)
                edit({
                  ...fields,
                  bindings: bindings.map((b) =>
                    b.uri.startsWith('secret://')
                      ? { ...b, uri: 'secret://' + next + '/' + b.uri.split('/').at(-1) }
                      : b,
                  ),
                })
              }}
            />
          </label>
          {id && (!identifier.test(id) || conflict) && (
            <p role="alert">
              {conflict ? 'This ID is in use.' : 'Use letters, digits, underscores or hyphens.'}
            </p>
          )}
          <fieldset>
            <legend>Transport</legend>
            <div className="segment">
              <Button
                type="button"
                aria-pressed={http}
                onClick={() => {
                  if (!http) {
                    clear()
                    edit(blank)
                  }
                }}
              >
                <Globe />
                Streamable HTTP
              </Button>
              <Button
                type="button"
                aria-pressed={!http}
                onClick={() => {
                  if (http) {
                    clear()
                    edit({ transport: 'stdio', command: '', args: [], auth: null, bindings: [] })
                  }
                }}
              >
                <SquareTerminal />
                STDIO
              </Button>
            </div>
          </fieldset>
          {http ? (
            <>
              <label>
                Endpoint URL
                <Input
                  type="url"
                  placeholder="https://example.com/mcp"
                  value={url}
                  onChange={(e) => edit({ ...fields, url: e.target.value })}
                />
              </label>
              {url && !validEndpoint && (
                <p role="alert">Use HTTP or HTTPS without credentials, query or fragment.</p>
              )}
              <label className="choice">
                <Switch
                  checked={!!auth}
                  disabled={bindings.length > 0}
                  onCheckedChange={(v) => edit({ ...fields, auth: v ? 'oauth' : null })}
                />
                Native OAuth in each harness
              </label>
            </>
          ) : (
            <>
              <label>
                Command
                <Input
                  value={command}
                  placeholder="npx"
                  onChange={(e) => edit({ ...fields, command: e.target.value })}
                />
              </label>
              <label>
                Arguments · one per line
                <textarea
                  rows={3}
                  value={args.join('\n')}
                  onChange={(e) =>
                    edit({ ...fields, args: e.target.value ? e.target.value.split('\n') : [] })
                  }
                />
              </label>
              {unsafe && (
                <p role="alert">
                  Remove credential flags and opaque tokens. Use an environment binding below.
                </p>
              )}
            </>
          )}
        </section>
        <section className="panel box">
          <div className="between flex-wrap">
            <h2>
              <KeyRound />
              {http ? 'Secret headers' : 'Environment'}
            </h2>
            {!auth && (
              <button
                type="button"
                className="text-action"
                disabled={!identifier.test(id)}
                onClick={addBinding}
              >
                <Plus />
                Add binding
              </button>
            )}
          </div>
          {auth ? (
            <p>Each harness manages sign-in. Turn off OAuth to add headers.</p>
          ) : (
            <>
              {bindings.map(({ key, uri }, i) => {
                const stored = uri.startsWith('secret://')
                const [server, secretKey] = uri.slice(9).split('/')
                return (
                  <fieldset className="binding" key={i}>
                    <legend>Binding {i + 1}</legend>
                    <label>
                      {http ? 'Header' : 'Variable'}
                      <Input
                        value={key}
                        maxLength={64}
                        onChange={(e) => bind(i, { key: e.target.value, uri })}
                      />
                    </label>
                    <label>
                      Source
                      <select
                        value={stored ? 'secret' : 'env'}
                        onChange={(e) =>
                          bind(i, {
                            key,
                            uri:
                              e.target.value === 'secret'
                                ? 'secret://' + id + '/' + key
                                : 'env://' + key,
                          })
                        }
                      >
                        <option value="secret">Local secret</option>
                        <option value="env">Environment</option>
                      </select>
                    </label>
                    {stored ? (
                      <>
                        <label>
                          Secret key
                          <Input
                            maxLength={64}
                            value={secretKey}
                            onChange={(e) =>
                              bind(i, { key, uri: 'secret://' + server + '/' + e.target.value })
                            }
                          />
                        </label>
                        <label>
                          New value
                          <Input
                            type="password"
                            data-index={i}
                            onInput={(e) => {
                              const present = !!e.currentTarget.value
                              markFilled((old) =>
                                present
                                  ? [...old.filter((x) => x !== i), i]
                                  : old.filter((x) => x !== i),
                              )
                            }}
                            autoComplete="new-password"
                            placeholder="Leave blank to keep"
                          />
                        </label>
                      </>
                    ) : (
                      <label>
                        Environment name
                        <Input
                          value={uri.slice(6)}
                          onChange={(e) => bind(i, { key, uri: 'env://' + e.target.value })}
                        />
                      </label>
                    )}
                    <code>{uri}</code>
                    <button
                      type="button"
                      className="text-action"
                      onClick={() => {
                        clear()
                        edit({ ...fields, bindings: bindings.filter((_, j) => i !== j) })
                      }}
                    >
                      <X />
                      Unbind
                    </button>
                    {stored &&
                      current &&
                      current.connection?.bindings.some((b) => b.uri === uri) && (
                        <button
                          type="button"
                          className="text-action"
                          onClick={() => {
                            if (
                              confirm(
                                'Delete this local credential now? All references will stop resolving.',
                              )
                            )
                              void action(async () => {
                                clear()
                                await api('secrets', 'DELETE', { id: server, key: secretKey })
                                notify('Stored value deleted.')
                              })
                          }}
                        >
                          Delete stored value
                        </button>
                      )}
                  </fieldset>
                )
              })}
              {duplicate && (
                <p role="alert">
                  Use distinct secret keys for replacement values. Leave values blank to reuse a
                  reference.
                </p>
              )}
              {!validBindings && (
                <p role="alert">Check the key format and use a unique name for each binding.</p>
              )}
              <p>
                Local secrets are write-only in secrets.json. Environment variables must be
                available to the harness.{' '}
                {bindings.length > 0 &&
                  'New values get fresh references. Live credentials stay unchanged until sync.'}
              </p>
            </>
          )}
        </section>
      </div>
      <div className="stack">
        <section className="panel box">
          <h2>Harness targets</h2>
          <div>
            {ids.map((h) => (
              <label className="target" key={h}>
                <Checkbox
                  disabled={!inventory.enabled.includes(h)}
                  checked={harnesses.includes(h)}
                  onCheckedChange={() => target(toggle(harnesses, h))}
                />
                <HarnessName id={h} />
                <small>
                  {(
                    {
                      disabled: 'Disabled',
                      off: 'Off',
                      [skip]: 'Skipped',
                      [plugin]: 'Plugin',
                    } as Record<string, string>
                  )[status(h)] ?? 'On'}
                </small>
              </label>
            ))}
          </div>
          <div role="status">
            {!usable && (
              <p className="warning">
                Choose at least one enabled target that can run this server.
              </p>
            )}
            {status('antigravity') === skip && (
              <p className="warning">
                Antigravity v0.1 has no dynamic headers helper. This server will be skipped to keep
                credentials out of backups. <code>{skip}</code>
              </p>
            )}
            {ids
              .filter((h) => status(h) === plugin)
              .map((h) => (
                <p className="warning" key={h}>
                  An enabled plugin already covers this endpoint on {labels[h]}. AgentHub skips this
                  target to avoid duplicate launches.
                </p>
              ))}
            {effective && !ids.some((h) => status(h) === plugin) && (
              <p>No matching plugins on selected targets.</p>
            )}
          </div>
          <Button
            className="secondary"
            type="button"
            disabled={!valid || busy}
            onClick={() => void action(preview)}
          >
            Check plugin coverage
          </Button>
        </section>
        <aside className="guide">
          <ShieldCheck />
          <p>
            Server definitions go into <code>mcp.toml</code>. Review the changes before syncing.
          </p>
        </aside>
      </div>
      <div className="actions">
        {message && <p role="status">{message}</p>}
        {current && (
          <button
            className="text-action"
            type="button"
            disabled={busy}
            onClick={() => {
              if (confirm('Remove this definition from mcp.toml?'))
                void action(async () => {
                  clear()
                  await api('mcp', 'DELETE', { id, revision: current.revision })
                  await reload('')
                })
            }}
          >
            Remove server
          </button>
        )}
        <Button
          className="secondary"
          type="button"
          disabled={busy}
          onClick={() => {
            clear()
            cancel()
          }}
        >
          Cancel
        </Button>
        <Button className="primary" type="submit" disabled={!valid || !usable || busy}>
          {current ? 'Save changes' : 'Add server'}
        </Button>
      </div>
    </form>
  )
}
