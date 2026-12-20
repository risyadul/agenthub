import { useState } from 'react'
import { BookOpen, Boxes, ScanLine, LockKeyhole, ShieldCheck } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { api } from '../api/client'
import { failure, HarnessName, useInventory, type Props } from './shared'

const statuses = {
  adopt: 'Ready to import',
  locked: 'Locked · managed by the app',
  quarantined: 'Unmanaged · migrate inline URL or argument credentials to env or headers first.',
  plugin: 'Unmanaged · covered by a plugin',
  skip_headers: 'Unmanaged · Antigravity has no headers helper',
  unsupported: 'Unmanaged · unsupported settings',
}
type Discovery = {
  harness: string
  status: keyof typeof statuses
  http: boolean
  bindings: string[]
}
type Plan = {
  servers: Record<string, Discovery[]>
  skills: { name: string; copies: string[]; diffs: string[]; external: boolean }[]
  dangling: [string, string][]
  rotate: boolean
}
export function ImportView({ refresh }: Props) {
  const { data, loading } = useInventory<Plan>('adopt')
  const [choices, choose] = useState<Record<string, string>>({})
  const [cleanup, select] = useState<number[]>([])
  const [confirmed, confirm] = useState(false)
  const [busy, lock] = useState(false)
  const [message, notify] = useState('')
  const [done, finish] = useState(false)
  if (!data) return loading
  const servers = Object.entries(data.servers)
  const rows = Object.values(data.servers).flat()
  const keys = rows.reduce((n, d) => n + d.bindings.length, 0)
  const actionable =
    rows.some((d) => d.status === 'adopt') ||
    data.skills.some((s) => !s.diffs.length || Object.hasOwn(choices, s.name)) ||
    !!cleanup.length
  const rotation = data.rotate && (
    <p className="warning">
      Rotate credentials that were stored in plaintext. Old copies may remain in harness backups.
    </p>
  )
  if (done)
    return (
      <section className="panel box" role="status">
        <h2>Import complete</h2>
        <p>
          Restart affected harness sessions to pick up the new connections. Review pending changes
          in Overview.
        </p>
        {rotation}
      </section>
    )
  return (
    <div className="stack">
      <section className="scan between">
        <div>
          <h2>
            <ScanLine />
            Local scan complete
          </h2>
          <p>No files have changed.</p>
        </div>
        <div className="totals">
          {[
            [servers.length, 'Server names'],
            [data.skills.length, 'Skills'],
            [keys, 'Bindings'],
          ].map(([n, title]) => (
            <div key={title}>
              <strong>{n}</strong>
              {title}
            </div>
          ))}
        </div>
      </section>
      {servers.length > 0 && (
        <section className="panel box">
          <h2>
            <Boxes />
            Discovered servers
          </h2>
          <p>Only exact names are grouped. Each server keeps its existing harness assignments.</p>
          <div>
            {servers.map(([name, list]) => (
              <div className="discovery" key={name}>
                <strong>{name}</strong>
                <div className="stack">
                  {list.map((d) => (
                    <div className="origin" key={d.harness}>
                      <HarnessName id={d.harness} />
                      <div>
                        <p
                          className={
                            d.status === 'adopt'
                              ? 'ready'
                              : d.status === 'quarantined'
                                ? 'warning'
                                : ''
                          }
                        >
                          {d.status === 'locked' && <LockKeyhole className="inline" />}{' '}
                          {statuses[d.status]}
                        </p>
                        {!!d.bindings.length && (
                          <code>
                            {d.http ? 'Headers' : 'Env'} · {d.bindings.join(', ')}
                          </code>
                        )}
                      </div>
                    </div>
                  ))}
                </div>
              </div>
            ))}
          </div>
        </section>
      )}
      {keys > 0 && (
        <aside className="guide">
          <ShieldCheck />
          <div>
            <p>
              Values move to the private, write-only <code>secrets.json</code> store. Only secret
              references enter <code>mcp.toml</code>.
            </p>
            {rotation}
          </div>
        </aside>
      )}
      {data.skills.length > 0 && (
        <section className="panel box">
          <h2>
            <BookOpen />
            Skill copies
          </h2>
          {data.skills.map((s) => (
            <div key={s.name} className="discovery">
              <strong>{s.name}</strong>
              <div className="stack">
                <p>
                  {s.copies.join(' · ')} ·{' '}
                  {s.external
                    ? 'Read-only mount'
                    : s.diffs.length
                      ? 'Different copies'
                      : 'Ready to import'}
                </p>
                {s.diffs.map((diff) => (
                  <code className="diff" key={diff}>
                    {diff}
                  </code>
                ))}
                {s.diffs.length > 0 &&
                  (s.external ? (
                    <p>Resolve conflicting external mounts manually.</p>
                  ) : (
                    <label>
                      Canonical copy for {s.name}
                      <select
                        value={Object.hasOwn(choices, s.name) ? choices[s.name] : ''}
                        onChange={(e) => {
                          const next = { ...choices, [s.name]: e.target.value }
                          if (!e.target.value) delete next[s.name]
                          choose(next)
                          confirm(false)
                        }}
                      >
                        <option value="">Leave unmanaged</option>
                        {s.copies.map((c) => (
                          <option key={c} value={c}>
                            {c} / SKILL.md
                          </option>
                        ))}
                      </select>
                    </label>
                  ))}
              </div>
            </div>
          ))}
        </section>
      )}
      {!!data.dangling.length && (
        <section className="panel box">
          <h2>Dangling links</h2>
          <p>Select broken links to remove during import. Targets are left untouched.</p>
          {data.dangling.map(([root, name], i) => (
            <label key={i} className="choice">
              <Checkbox
                checked={cleanup.includes(i)}
                onCheckedChange={(v) => {
                  select(v ? [...cleanup, i] : cleanup.filter((x) => x !== i))
                  confirm(false)
                }}
              />
              Remove {root} / {name}
            </label>
          ))}
        </section>
      )}
      {actionable ? (
        <div className="actions">
          <label className="choice">
            <Checkbox checked={confirmed} onCheckedChange={(v) => confirm(v)} />
            Import all ready items and apply my selections
          </label>
          <Button
            className="primary"
            disabled={!confirmed || busy}
            onClick={async () => {
              lock(true)
              try {
                await api('adopt', 'POST', {
                  confirmed,
                  choices,
                  cleanup: cleanup.map((i) => data.dangling[i]),
                })
                finish(true)
                await refresh()
              } catch (e) {
                notify(failure(e))
                confirm(false)
              } finally {
                lock(false)
              }
            }}
          >
            Confirm import
          </Button>
        </div>
      ) : (
        <p>No items selected for import.</p>
      )}
      {message && <p role="alert">{message}</p>}
    </div>
  )
}
