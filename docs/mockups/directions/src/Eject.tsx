import { useState } from 'react'
import {
  AlertTriangle,
  ArrowRight,
  CircleCheck,
  FileOutput,
  ShieldCheck,
  Unplug,
} from 'lucide-react'
import { NativeSelect } from '@/components/ui/native-select'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Mark } from './Art'
import { harnesses, type Item } from './data'

const choices = [
  ['Environment variables', 'Replace stored values with references.'],
  [
    'Remove servers that require secrets',
    'Delete their entries from harness files. Restore other servers normally.',
  ],
  [
    'Write plaintext',
    'Copy values from the local 0600 secret store into harness config files with 0600 permissions.',
  ],
]
type Props = { servers: Item[]; eject: (selected: Item[]) => void; cancel: () => void }
export function Eject({ servers, eject, cancel }: Props) {
  const [scope, setScope] = useState('')
  const [mode, setMode] = useState(0)
  const [ok, confirm] = useState(false)
  const [finished, finish] = useState('')
  const selected = servers.filter((item) => !scope || item.name === scope)
  const secrets = selected.some((x) => x.secretKey)
  if (finished || !servers.length)
    return (
      <section className="panel empty">
        <CircleCheck />
        <h2>{finished || 'No synced servers'}</h2>
        <p>
          {finished
            ? 'Demo complete. Restart the affected harnesses to reload their native configuration.'
            : 'There is nothing to eject.'}
        </p>
        <Button className="secondary" onClick={cancel}>
          Back to overview
        </Button>
      </section>
    )
  return (
    <div className="stack">
      <div className="eject-layout">
        <section className="panel options">
          <h2>
            <Unplug />
            What to eject
          </h2>
          <NativeSelect
            aria-label="Servers to eject"
            value={scope}
            onChange={(e) => {
              setScope(e.target.value)
              confirm(false)
              setMode(0)
            }}
          >
            <option value="">All synced servers ({servers.length})</option>
            {servers.map((item) => (
              <option key={item.name}>{item.name}</option>
            ))}
          </NativeSelect>
          {secrets ? (
            <>
              <h3>Secret bindings</h3>
              {choices.map(([title, description], i) => (
                <label className="choice" key={title}>
                  <input
                    type="radio"
                    name="bindings"
                    checked={mode === i}
                    onChange={() => {
                      setMode(i)
                      confirm(false)
                    }}
                  />
                  <span>
                    <strong>{title}</strong>
                    <span>{description}</span>
                  </span>
                </label>
              ))}
            </>
          ) : (
            <p>No secret bindings to replace.</p>
          )}
        </section>
        <section className="panel restore">
          <h2>
            <FileOutput />
            Native configuration
          </h2>
          {harnesses.map((name, i) => {
            const targets = selected.filter((item) => item.targets.includes(i))
            const plain = targets.filter((item) => !item.secretKey || mode !== 1)
            const protectedItems = targets.filter((item) => item.secretKey)
            return (
              <article key={name}>
                <strong>
                  <Mark index={i} />
                  {name}
                </strong>
                <p>
                  {!targets.length
                    ? 'No changes.'
                    : plain.length
                      ? 'Restore direct commands or URLs for ' +
                        plain.map((item) => (i === 0 && item.alias) || item.name).join(', ') +
                        '.'
                      : 'No direct entries to restore.'}
                </p>
                {!!protectedItems.length && (
                  <code>
                    {mode === 1
                      ? 'Remove ' +
                        protectedItems.map((x) => (i === 0 && x.alias) || x.name).join(', ')
                      : mode === 2
                        ? 'Local file · plaintext (0600)'
                        : [
                            'Replace secrets with ${ENV_VAR}',
                            'Use env_vars or env_http_headers',
                            'Replace the <SET_IN_MCP_CONFIG> placeholder with your value before use.',
                          ][i]}
                  </code>
                )}
              </article>
            )
          })}
        </section>
      </div>
      <aside className={mode === 2 ? 'guide risky' : 'guide'}>
        {mode === 2 ? <AlertTriangle /> : <ShieldCheck />}
        <div>
          <strong>
            {mode === 2
              ? 'Backups can expose plaintext credentials'
              : secrets && mode === 0
                ? 'Set variables before restarting'
                : 'Only the selected servers will change'}
          </strong>
          <p>
            {mode === 2
              ? 'Use this option only if you accept the risk of secrets in configuration files and backups.'
              : secrets && mode === 0
                ? 'Set environment variables in the harness launch environment. Desktop apps may not inherit shell exports.'
                : 'Other harness settings remain unchanged.'}
          </p>
        </div>
      </aside>
      <div className="between flow-actions">
        <label className="check">
          <Checkbox checked={ok} onCheckedChange={confirm} />
          <span>
            Stop managing these servers and discard their pending changes.
            {mode === 2 && ' I also accept writing plaintext credentials.'}
          </span>
        </label>
        <div className="flex gap-3">
          <Button className="secondary" onClick={cancel}>
            Cancel
          </Button>
          <Button
            className="primary"
            disabled={!ok}
            onClick={() => {
              finish(
                'Ejected ' + selected.length + (selected.length === 1 ? ' server' : ' servers'),
              )
              eject(selected)
            }}
          >
            Confirm eject <ArrowRight />
          </Button>
        </div>
      </div>
    </div>
  )
}
