import { useState } from 'react'
import { AlertTriangle, FileCode2, History, LockKeyhole, RefreshCw } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { api, StoreBusy } from '../api/client'
import type { Review } from '../api/generated'
import { labels } from '../inventory'
import { failure, HarnessName, type Props } from './shared'
import { Diff, Result, usePreview } from './review'

type Choice = { action: string; alias: string; handle?: string }
export function SyncView({ refresh }: Props) {
  const [version, reset] = useState(0)
  const [done, setDone] = useState<{ title: string; data: Review }>()
  return (
    <div className="stack">
      {done && <Result {...done} />}
      <Plan
        key={version}
        finish={async (title, data) => {
          setDone({ title, data })
          window.scrollTo(0, 0)
          await refresh()
          reset((v) => v + 1)
        }}
      />
    </div>
  )
}

function Plan({ finish }: { finish: (title: string, data: Review) => Promise<void> }) {
  const [selected, select] = useState('')
  const [choices, choose] = useState<Record<string, Choice>>({})
  const [transaction, pick] = useState('')

  const [busy, lock] = useState(false)
  const [message, notify] = useState('')
  const resolutions = Object.entries(choices).flatMap(([key, { action, alias, handle }]) => {
    const [harness, server] = key.split('/')
    if (!action || (action === 'rename' && !/^[\w-]{1,64}$/.test(alias))) return []
    return [
      {
        harness,
        server: handle ?? server,
        resolution: action === 'rename' ? 'rename:' + alias : action,
      },
    ]
  })
  const { data, current, status, reload } = usePreview('sync/preview', { resolutions })
  if (!data) return status
  const rows = data.harnesses
  const here =
    rows.find((h) => h.id === selected) ??
    rows.find((h) => h.collisions.length || h.changed) ??
    rows[0]
  const conflicts = new Set([
    ...Object.keys(choices),
    ...rows.flatMap((h) => h.collisions.map((server) => h.id + '/' + server)),
  ])
  const pending = data.skills.length > 0 || rows.some((h) => h.changed)
  const blocked = !current || current.blocked || rows.some((h) => h.collisions.length > 0) || busy
  const tx = data.rollback.find((t) => t.id === transaction) ?? data.rollback[0]
  async function commit(rollback: boolean, plaintext = false) {
    lock(true)
    notify('')
    try {
      const body = rollback
        ? {
            transaction_id: tx.id,
            secrets_policy: plaintext ? 'materialize-plaintext' : 'env-placeholders',
            confirm_plaintext: plaintext,
          }
        : { resolutions, revision: current?.revision }
      const result = await api<Review>(rollback ? 'sync/rollback' : 'sync/apply', 'POST', {
        ...body,
        confirmed: true,
      })
      await finish(rollback ? 'Rollback complete' : 'Sync complete', result)
    } catch (e) {
      notify(failure(e))
      lock(false)
      if (e instanceof StoreBusy) {
        choose({})
        reload()
      }
    }
  }

  return (
    <>
      {!!rows.length && (
        <div className="review-tabs" role="group" aria-label="Harness to review">
          {rows.map((h) => (
            <button key={h.id} aria-pressed={here === h} onClick={() => select(h.id)}>
              <HarnessName id={h.id} />
              <small>{h.collisions.length ? 'Conflict' : h.changed ? 'Pending' : 'In sync'}</small>
            </button>
          ))}
        </div>
      )}
      {[...conflicts].map((key) => {
        const [id, server] = key.split('/')
        const { action, alias } = choices[key] ?? { action: '', alias: '' }
        const invalid =
          action === 'rename' &&
          (!/^[\w-]{1,64}$/.test(alias) ||
            !!current?.harnesses.find((h) => h.id === id)?.collisions.includes(server))
        function change(value: Choice) {
          const handle =
            choices[key]?.handle ??
            (Object.hasOwn(data!.handles, server) ? data!.handles[server] : undefined)
          choose({ ...choices, [key]: { ...value, handle } })
          notify('')
        }
        return (
          <div className="collision" key={key}>
            <AlertTriangle />
            <div>
              <strong>
                {labels[id]} already has {server}
              </strong>
              <p>
                {action === 'takeover'
                  ? 'Replace the native entry and move its environment and header values to <data_dir>/secrets.json (0600).'
                  : action === 'exclude'
                    ? 'Keep the native entry and exclude this harness for this server.'
                    : invalid
                      ? 'Enter an unused alias of 1–64 letters, digits, underscores or hyphens.'
                      : action === 'rename'
                        ? 'Keep the existing entry and add the new server under an alias.'
                        : 'Choose how to handle the existing entry before applying sync.'}
              </p>
            </div>
            <select
              disabled={busy}
              aria-label={'Resolve ' + server + ' on ' + labels[id]}
              value={action}
              onChange={(e) => change({ action: e.target.value, alias })}
            >
              <option value="">Choose action</option>
              <option value="rename">Rename</option>
              <option value="takeover">Take over</option>
              <option value="exclude">Exclude harness</option>
            </select>
            {action === 'rename' && (
              <label>
                Alias for {server} on {labels[id]}
                <Input
                  disabled={busy}
                  value={alias}
                  aria-invalid={invalid}
                  maxLength={64}
                  onChange={(e) => change({ action, alias: e.target.value })}
                />
              </label>
            )}
          </div>
        )
      })}
      {status}
      {current && here && (
        <section className="panel box">
          <div className="between flex-wrap gap-2">
            <h2>
              <FileCode2 />
              {here.file}
            </h2>
            <p className="flex gap-2 items-center">
              <LockKeyhole />
              Secrets redacted
            </p>
          </div>
          {here.diff ? (
            <Diff text={here.diff} />
          ) : (
            <p>
              {here.collisions.length
                ? 'Resolve the conflict to preview changes.'
                : here.changed
                  ? 'Only ownership, runtime bindings or formatting will change.'
                  : 'No server changes for this harness.'}
            </p>
          )}
        </section>
      )}
      {current && !!current.skills.length && (
        <section className="panel box">
          <h2>Skill changes</h2>
          <div>
            {current.skills.map((s, i) => (
              <code className="block" key={i}>
                {s}
              </code>
            ))}
          </div>
        </section>
      )}
      {current &&
        [
          ...current.notices,
          ...rows.flatMap((h) => h.notices.map((n) => labels[h.id] + ' · ' + n)),
        ].map((note, i) => (
          <p className="warning" key={i}>
            {note}
          </p>
        ))}
      {message && <p role="alert">{message}</p>}
      <div className="actions">
        <p>
          {pending || conflicts.size
            ? 'Apply the reviewed changes across all enabled harnesses.'
            : 'No pending changes.'}
        </p>
        <Button
          className="primary"
          disabled={blocked || !pending}
          onClick={() => void commit(false)}
        >
          <RefreshCw />
          Apply sync
        </Button>
      </div>
      {tx && (
        <section className="panel box rollback">
          <h2>
            <History />
            Rollback
          </h2>
          <label>
            Transaction
            <select
              disabled={busy}
              value={tx.id}
              onChange={(e) => {
                pick(e.target.value)
              }}
            >
              {data.rollback.map((item, i) => (
                <option key={item.id} value={item.id}>
                  {i === 0 ? 'Latest · ' : ''}
                  {labels[item.target] ?? 'Skills'} · {item.id.slice(-8)}
                </option>
              ))}
            </select>
          </label>
          <code className="transaction-id">{tx.id}</code>
          <Rollback
            key={tx.id}
            available={tx.plaintext_available}
            busy={busy || !current}
            commit={(value) => void commit(true, value)}
          />
        </section>
      )}
    </>
  )
}

// Remount for the effective ID, including when refreshed history changes
// the implicit selection or removes the transaction that was selected.
function Rollback({
  available,
  busy,
  commit,
}: {
  available: boolean
  busy: boolean
  commit: (plaintext: boolean) => void
}) {
  const [plain, materialize] = useState(false)
  const [confirmed, confirm] = useState(false)
  return (
    <>
      {available && (
        <>
          <label className="choice">
            <Checkbox
              disabled={busy}
              checked={plain}
              onCheckedChange={(value) => {
                materialize(value)
                confirm(false)
              }}
            />
            Restore plaintext instead of safe placeholders
          </label>
          {plain && (
            <label className="choice warning">
              <Checkbox disabled={busy} checked={confirmed} onCheckedChange={confirm} />I accept
              writing credentials to restricted files. Future backups may contain plaintext. Rotate
              exposed credentials.
            </label>
          )}
        </>
      )}
      <Button
        className="secondary justify-self-end"
        disabled={busy || (plain && !confirmed)}
        onClick={() => {
          commit(plain && confirmed)
          confirm(false)
        }}
      >
        Roll back transaction
      </Button>
    </>
  )
}
