import { useEffect, useRef, useState } from 'react'
import { FileOutput, Unplug, X } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { api, hasSession, StoreBusy } from '../api/client'
import type { Review } from '../api/generated'
import { failure, HarnessName } from './shared'
import { Diff, Result, usePreview } from './review'

const policies = [
  [
    'env-placeholders',
    'Environment variables',
    'Use ${VAR} in Claude Code, env_vars or env_http_headers in Codex, and <SET_IN_MCP_CONFIG> in Antigravity.',
  ],
  ['omit', 'Remove servers that need secrets', 'Keep other servers as native entries.'],
  [
    'materialize-plaintext',
    'Write plaintext',
    'Copy stored values to restricted harness files. Antigravity inherits matching environment variables.',
  ],
]
export function EjectDialog({
  close,
  refresh,
}: {
  close: () => void
  refresh: () => Promise<boolean>
}) {
  const modal = useRef<HTMLDialogElement>(null)
  const [server, scope] = useState('')
  const [policy, choose] = useState('env-placeholders')
  const [copy, toggle] = useState(false)
  const [ok, confirm] = useState(false)
  const [done, finish] = useState<Review>()
  const [message, notify] = useState('')
  const [stale, setStale] = useState(false)
  const [busy, lock] = useState(false)
  const options = { server: server || undefined, secrets_policy: policy, copy_skills: copy }
  const { data, current, status, reload } = usePreview('eject', { ...options, dry_run: true })
  const plain = policy === 'materialize-plaintext'
  useEffect(() => {
    modal.current?.showModal()
  }, [])
  function reset() {
    confirm(false)
    notify('')
  }
  async function showResult(result: Review) {
    lock(true)
    try {
      setStale(!(await refresh()))
    } finally {
      finish(result)
      modal.current?.scrollTo(0, 0)
      lock(false)
    }
  }
  async function eject() {
    lock(true)
    let result: Review
    try {
      result = await api<Review>('eject', 'POST', {
        ...options,
        dry_run: false,
        revision: current?.revision,
        confirmed: true,
        confirm_plaintext: plain && ok,
      })
    } catch (e) {
      if (!hasSession()) await refresh()
      else if (e instanceof StoreBusy) {
        scope('')
        choose('env-placeholders')
        toggle(false)
        reload()
      }
      notify(failure(e))
      confirm(false)
      lock(false)
      return
    }
    await showResult(result)
  }
  return (
    <dialog
      ref={modal}
      className="popup eject"
      aria-labelledby="eject-title"
      onCancel={(e) => {
        if (busy) e.preventDefault()
      }}
      onClose={close}
    >
      <div className="between">
        <h2 id="eject-title">
          <Unplug />
          Eject servers
        </h2>
        <Button
          aria-label="Close"
          className="secondary"
          disabled={busy}
          onClick={() => modal.current?.close()}
        >
          <X />
        </Button>
      </div>
      {done ? (
        <div className="stack">
          <Result data={done} title="Eject complete" />
          {stale && (
            <>
              <p role="alert">Eject succeeded, but the inventory could not be refreshed.</p>
              <Button
                className="secondary justify-self-start"
                disabled={busy}
                onClick={() => void showResult(done)}
              >
                Retry inventory refresh
              </Button>
            </>
          )}
        </div>
      ) : !data ? (
        status
      ) : !data.servers.length && !data.managed_skills && !data.unverified_aliases ? (
        <p>No synced servers or skills to eject.</p>
      ) : (
        <div className="stack">
          <p>
            Stop managing synced servers and restore standalone entries. Staged assignments stay in
            your configuration.
          </p>
          <div className="eject-layout">
            <div className="stack">
              <label>
                <strong>Servers to eject</strong>
                <select
                  disabled={busy || data.unverified_aliases}
                  value={server}
                  onChange={(e) => {
                    reset()
                    scope(e.target.value)
                  }}
                >
                  <option value="">
                    All synced servers{!data.unverified_aliases && ` (${data.servers.length})`}
                  </option>
                  {data.servers.map((name) => (
                    <option
                      key={name}
                      value={Object.hasOwn(data.handles, name) ? data.handles[name] : name}
                    >
                      {name}
                    </option>
                  ))}
                </select>
              </label>
              <fieldset disabled={busy}>
                <legend>Credential policy</legend>
                {policies.map(([value, title, detail]) => (
                  <label className="policy-option" key={value}>
                    <input
                      type="radio"
                      name="policy"
                      checked={value === policy}
                      onChange={() => {
                        reset()
                        choose(value)
                      }}
                    />
                    <span>
                      <strong>{title}</strong>
                      <span>{detail}</span>
                    </span>
                  </label>
                ))}
              </fieldset>
              {data.managed_skills && (
                <label className="choice">
                  <Checkbox
                    disabled={busy}
                    checked={copy}
                    onCheckedChange={(value) => {
                      reset()
                      toggle(value)
                    }}
                  />
                  Copy all managed skills to standalone folders
                </label>
              )}
            </div>
            <section className="stack native">
              <h3 className="flex items-center gap-2">
                <FileOutput />
                Native configuration
              </h3>
              {status}
              {current?.harnesses.map((h) => (
                <article key={h.id}>
                  <HarnessName id={h.id} />
                  <Diff text={h.native || 'No entries to restore.'} />
                  {h.diff && (
                    <details>
                      <summary>View diff</summary>
                      <Diff text={h.diff} />
                    </details>
                  )}
                </article>
              ))}
            </section>
          </div>
          <aside className="guide">
            <div>
              {plain && <strong>Backups can expose plaintext credentials</strong>}
              {current?.notices.map((n) => (
                <p key={n}>{n}</p>
              ))}
            </div>
          </aside>
          {message && <p role="alert">{message}</p>}
          <label className="choice">
            <Checkbox
              disabled={busy || !current || current.blocked}
              checked={ok}
              onCheckedChange={confirm}
            />
            {plain
              ? 'I accept writing plaintext credentials and the risk of exposure in backups.'
              : 'I confirm these changes to the selected harness files.'}
          </label>
          <div className="actions">
            <Button className="secondary" disabled={busy} onClick={() => modal.current?.close()}>
              Cancel
            </Button>
            <Button
              className="primary"
              disabled={
                !current ||
                current.blocked ||
                busy ||
                !ok ||
                (!current.servers.length && !current.unverified_aliases && !copy)
              }
              onClick={() => void eject()}
            >
              Confirm eject
            </Button>
          </div>
        </div>
      )}
    </dialog>
  )
}
