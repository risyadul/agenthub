import { useState } from 'react'
import { ArrowRight, Check, CircleCheck, FolderSearch, ShieldCheck } from 'lucide-react'
import { NativeSelect } from '@/components/ui/native-select'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Mark } from './Art'
import { harnesses, isServer, type Item } from './data'
import { discoveries } from './relayData'

const unmanaged = [
  [
    'old-maps',
    0,
    'Dangling symlink',
    'The skill folder is missing. Repair the link before importing.',
  ],
  ['node_repl', 1, 'Locked entry', 'Codex manages this built-in server.'],
  ['lens-kit', 0, 'Plugin coverage', 'An active plugin already serves this endpoint.'],
  [
    'legacy-feed',
    2,
    'Inline secret',
    'Remove the URL credential and use native OAuth on Antigravity before importing.',
  ],
] as const

const quantity = (n: number, kind: string) => n + ' ' + kind + (n === 1 ? '' : 's')
type Props = { items: Item[]; adopt: (items: Item[]) => void; skip: () => void }
export function ImportSetup({ items, adopt, skip }: Props) {
  const available = discoveries.filter(
    (item) => !items.some((x) => x.name.toLowerCase() === item.name),
  )
  const [picked, setPicked] = useState(
    available.filter((x) => x.name !== 'archive-notes').map((x) => x.name),
  )
  const [source, setSource] = useState('')
  const selected = available.filter((x) => picked.includes(x.name))
  const drift = picked.includes('archive-notes')
  const importSelection = () =>
    adopt(selected.map((item) => (item.name === 'archive-notes' ? { ...item, source } : item)))
  return (
    <div className="stack">
      <section className="scan">
        <div className="subject">
          <i>
            <FolderSearch />
          </i>
          <div>
            <h2>Sample scan complete</h2>
            <p>3 harnesses · {quantity(available.length, 'item')} available</p>
          </div>
        </div>
        <div className="found">
          {harnesses.map((name, i) => (
            <div key={name}>
              <Mark index={i} />
              <div>
                <strong>{name}</strong>
                <p>
                  {quantity(
                    available.filter((x) => x.targets.includes(i) && isServer(x)).length,
                    'server',
                  )}{' '}
                  ·{' '}
                  {quantity(
                    available.filter((x) => x.targets.includes(i) && !isServer(x)).length,
                    'skill',
                  )}
                </p>
              </div>
            </div>
          ))}
        </div>
      </section>
      {!available.length ? (
        <div className="panel empty">
          <CircleCheck />
          <h2>No new items to import</h2>
        </div>
      ) : (
        <section className="panel discoveries">
          <div className="between">
            <h2>Discovered servers and skills</h2>
            <button
              className="text-action"
              onClick={() =>
                setPicked(selected.length === available.length ? [] : available.map((x) => x.name))
              }
            >
              {selected.length === available.length ? 'Skip all' : 'Select all'}
            </button>
          </div>
          {available.map((item) => {
            const chosen = picked.includes(item.name)
            return (
              <div key={item.name}>
                <label className="discovery">
                  <Checkbox
                    aria-label={'Adopt ' + item.name}
                    checked={chosen}
                    onCheckedChange={(value) =>
                      setPicked(
                        value ? [...picked, item.name] : picked.filter((n) => n !== item.name),
                      )
                    }
                  />
                  <item.icon />
                  <strong>{item.name}</strong>
                  <span>{isServer(item) ? item.kind + ' server' : 'Skill'}</span>
                  <span className="origins">
                    {item.targets.map((i) => (
                      <span key={i}>
                        <Mark index={i} />
                        {harnesses[i]}
                      </span>
                    ))}
                  </span>
                  <span className={chosen ? 'adopting' : ''}>
                    {chosen ? (
                      <>
                        <Check />
                        Adopt
                      </>
                    ) : (
                      'Skip'
                    )}
                  </span>
                </label>
                {item.name === 'archive-notes' && (
                  <div className="drift">
                    <p>
                      Copies differ.{' '}
                      {chosen ? 'Choose which version to keep.' : 'Skipped until you pick a copy.'}
                    </p>
                    {chosen && (
                      <NativeSelect
                        aria-label="Keep skill copy"
                        value={source}
                        onChange={(e) => setSource(e.target.value)}
                      >
                        <option value="">Select a copy</option>
                        <option>Claude Code</option>
                        <option>Antigravity</option>
                      </NativeSelect>
                    )}
                  </div>
                )}
              </div>
            )
          })}
        </section>
      )}
      <section className="panel unmanaged">
        <h2>
          Left unmanaged <small>{unmanaged.length}</small>
        </h2>
        {unmanaged.map(([name, i, reason, detail]) => (
          <div key={name}>
            <strong>{name}</strong>
            <span>
              <Mark index={i} />
              {harnesses[i]}
            </span>
            <div>
              <strong>{reason}</strong>
              <p>{detail}</p>
            </div>
          </div>
        ))}
      </section>
      {picked.includes('pine-repo') && (
        <aside className="guide">
          <ShieldCheck />
          <div>
            <strong>Credential migration</strong>
            <p>
              AgentHub moves the pine-repo token into the local 0600 secret store (outside Git).
              Rotate it after import because backups may still contain it.
            </p>
          </div>
        </aside>
      )}
      <div className="flow-actions flex justify-end gap-3">
        <Button className="secondary" onClick={skip}>
          Skip import
        </Button>
        <Button
          className="primary"
          disabled={!selected.length || (drift && !source)}
          onClick={importSelection}
        >
          Adopt selected ({selected.length})<ArrowRight />
        </Button>
      </div>
    </div>
  )
}
