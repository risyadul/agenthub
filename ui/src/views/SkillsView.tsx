import { useState } from 'react'
import { BookOpen, Info, LockKeyhole } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Checkbox } from '@/components/ui/checkbox'
import { Switch } from '@/components/ui/switch'
import { api } from '../api/client'
import { failure, HarnessName, ids, toggle, useInventory, type Props } from './shared'

type Skill = {
  name: string
  external: boolean
  manual_only: boolean
  hide_from_menu: boolean
  harnesses: string[]
}
type Library = { skills: Skill[]; enabled: string[]; dangling: [string, string][] }

export function SkillsView({ refresh }: Props) {
  const { data, loading, set } = useInventory<Library>('skills')
  const [query, search] = useState('')
  const [name, select] = useState('')
  if (!data) return loading
  const matches = data.skills.filter((s) => s.name.toLowerCase().includes(query.toLowerCase()))
  const current = matches.find((s) => s.name === name) ?? matches[0]
  return (
    <div className="stack">
      <div className="library-layout">
        <section className="panel box library">
          <h2>
            <BookOpen />
            Library <small>{data.skills.length}</small>
          </h2>
          <Input
            aria-label="Find a skill"
            placeholder="Find a skill"
            value={query}
            onChange={(e) => search(e.target.value)}
          />
          <div>
            {matches.map((s) => (
              <button key={s.name} aria-pressed={s === current} onClick={() => select(s.name)}>
                {s.name}
                {s.external && <LockKeyhole aria-label="Read only" />}
              </button>
            ))}
          </div>
        </section>
        {current ? (
          <Policy
            key={current.name}
            skill={current}
            enabled={data.enabled}
            save={async (next) => {
              const { name, harnesses, manual_only, hide_from_menu } = next
              const targetsChanged =
                harnesses.length !== current.harnesses.length ||
                harnesses.some((h) => !current.harnesses.includes(h))
              await api('skills', 'PATCH', {
                name,
                ...(targetsChanged && { harnesses }),
                ...(manual_only !== current.manual_only && { manual_only }),
                ...(hide_from_menu !== current.hide_from_menu && { hide_from_menu }),
              })
              set({ ...data, skills: data.skills.map((s) => (s === current ? next : s)) })
              await refresh()
            }}
          />
        ) : (
          <section className="panel box">
            <h2>{query ? 'No matching skills' : 'No skills yet'}</h2>
            <p>
              {query
                ? 'Try a different name.'
                : 'Open Import to check your harnesses for existing skills.'}
            </p>
          </section>
        )}
      </div>
      {data.dangling.length > 0 && (
        <section className="panel box">
          <h2>Dangling links</h2>
          {data.dangling.map(([root, name]) => (
            <code key={root + name}>
              {root} / {name}
            </code>
          ))}
          <p>Review cleanup in Import.</p>
        </section>
      )}
    </div>
  )
}

function Policy({
  skill,
  enabled,
  save,
}: {
  skill: Skill
  enabled: string[]
  save: (s: Skill) => Promise<void>
}) {
  const [draft, edit] = useState(skill)
  const [busy, lock] = useState(false)
  const [message, notify] = useState('')
  const { manual_only, hide_from_menu, harnesses, external } = draft
  return (
    <div className="stack">
      <section className="panel box">
        <div>
          <h2>{draft.name}</h2>
          <p>{external ? 'External mount · Read only' : 'AgentHub library'}</p>
        </div>
        <div className="options">
          <label className="choice">
            <Switch
              checked={manual_only}
              onCheckedChange={(v) => edit({ ...draft, manual_only: v })}
            />
            Manual only
          </label>
          <label className="choice">
            <Switch
              checked={hide_from_menu}
              onCheckedChange={(v) => edit({ ...draft, hide_from_menu: v })}
            />
            Hide from slash menu
          </label>
        </div>
        <div>
          <div className="policy heads">
            <span>Harness</span>
            <span>Model invocation</span>
            <span>Slash menu</span>
          </div>
          {ids.map((id) => {
            const on = harnesses.includes(id)
            return (
              <div key={id} className="policy">
                <label className="choice">
                  <Checkbox
                    disabled={!enabled.includes(id)}
                    checked={on}
                    onCheckedChange={() => edit({ ...draft, harnesses: toggle(harnesses, id) })}
                  />
                  <HarnessName id={id} />
                </label>
                <span>
                  {!on
                    ? 'Off'
                    : external
                      ? 'Source policy'
                      : manual_only && id !== 'antigravity'
                        ? 'Manual only'
                        : 'Automatic'}
                </span>
                <span>
                  {!on
                    ? 'Off'
                    : external
                      ? 'Source policy'
                      : hide_from_menu && id !== 'codex'
                        ? 'Hidden'
                        : 'Visible'}
                </span>
              </div>
            )
          })}
        </div>
        <div role="status">
          {manual_only && harnesses.includes('antigravity') && (
            <p className="warning">
              Antigravity can still invoke this skill automatically. Turn it off here if that is
              unsafe.
            </p>
          )}
          {hide_from_menu && harnesses.includes('codex') && (
            <p className="warning">Codex keeps enabled skills in its slash menu.</p>
          )}
          {external && (
            <p className="warning">
              Only targeting applies to this read-only mount. To change invocation or menu behavior,
              copy the skill into the hub.
            </p>
          )}
        </div>
      </section>
      <aside className="guide">
        <Info />
        <p>
          Manual only stops automatic use where supported. Hiding a slash command leaves model
          access unchanged.
        </p>
      </aside>
      <div className="actions">
        <span role="status">{message}</span>
        <Button
          className="secondary"
          onClick={() => {
            edit(skill)
            notify('')
          }}
        >
          Reset
        </Button>
        <Button
          className="primary"
          disabled={busy}
          onClick={async () => {
            lock(true)
            try {
              await save(draft)
              notify('Saved for the next sync.')
            } catch (e) {
              notify(failure(e))
            } finally {
              lock(false)
            }
          }}
        >
          Save changes
        </Button>
      </div>
    </div>
  )
}
