import { useState } from 'react'
import { ArrowRight, BookOpen, Check, CircleHelp, Search } from 'lucide-react'
import { Checkbox } from '@/components/ui/checkbox'
import { Switch } from '@/components/ui/switch'
import { Input } from '@/components/ui/input'
import { Button } from '@/components/ui/button'
import { harnesses, type Item, type Change } from './data'
import { policy, hidden, warnings, updatePolicy } from './relayData'
import { Mark } from './Art'

type Props = { skills: Item[]; changes: Change[]; update: (item: Item) => void; review: () => void }
export function Skills({ skills, changes, update, review }: Props) {
  const [search, setSearch] = useState('')
  const [picked, select] = useState(skills[0]?.name ?? '')
  const visible = skills.filter((item) => item.name.includes(search.trim().toLowerCase()))
  const current = visible.find((item) => item.name === picked) ?? visible[0]
  return (
    <div className="skill-layout">
      <section className="panel library">
        <h2>
          Skill library <small>{skills.length}</small>
        </h2>
        <div className="skill-search">
          <Search />
          <Input
            aria-label="Filter skills"
            type="search"
            placeholder="Filter skills"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
        </div>
        {visible.map((item) => (
          <button key={item.name} aria-pressed={current === item} onClick={() => select(item.name)}>
            <item.icon />
            <strong>{item.name}</strong>
            {changes.some(
              (c) =>
                c.name === item.name &&
                (c.action === 'Update policy' || c.action === 'Adopt skill'),
            ) && <span aria-label="Pending change" className="dot" role="img" />}
          </button>
        ))}
      </section>
      {current ? (
        <div className="stack">
          <section className="panel policy">
            <div className="subject">
              <i>
                <current.icon />
              </i>
              <div>
                <h2>{current.name}</h2>
                <code>
                  {current.external ? 'external' : 'skills'}/{current.name}/SKILL.md
                </code>
              </div>
            </div>
            <div className="policy-controls">
              <label>
                <Switch
                  disabled={current.external}
                  checked={!!current.manualOnly}
                  onCheckedChange={(manualOnly) => update(updatePolicy(current, { manualOnly }))}
                />
                Manual only
              </label>
              <label>
                <Switch
                  disabled={current.external}
                  checked={!!current.hideFromMenu}
                  onCheckedChange={(hideFromMenu) =>
                    update(updatePolicy(current, { hideFromMenu }))
                  }
                />
                Hide from slash menu
              </label>
            </div>
            <div className="policy-grid heads">
              <span>Include harness</span>
              <span>Invocation</span>
              <span>Slash menu</span>
            </div>
            {harnesses.map((name, i) => {
              const included = current.targets.includes(i)
              return (
                <div className="policy-grid" key={name}>
                  <label className="check">
                    <Checkbox
                      checked={included}
                      aria-label={'Include ' + name}
                      onCheckedChange={(on) =>
                        update(
                          updatePolicy(current, {
                            targets: on
                              ? [...current.targets, i].sort()
                              : current.targets.filter((j) => j !== i),
                          }),
                        )
                      }
                    />
                    <strong>
                      <Mark index={i} />
                      {name}
                    </strong>
                  </label>
                  <span>{policy(current, i)}</span>
                  <span>{included ? (hidden(current, i) ? 'Hidden' : 'Visible') : '—'}</span>
                </div>
              )
            })}
            {warnings(current).map((note) => (
              <p className="warning" key={note}>
                {note}
              </p>
            ))}
          </section>
          <aside className="guide">
            <CircleHelp />
            <div>
              <strong>How policies work</strong>
              <p>
                Manual only requires an explicit request. Hiding a skill from the slash menu leaves
                automatic use unchanged.
              </p>
              <p>
                Both policies apply to the skill across all included harnesses. The table shows what
                each harness supports.
              </p>
            </div>
          </aside>
          <div className="between flow-actions">
            <p>
              <Check />
              Edits are staged until sync.
            </p>
            <Button className="primary" onClick={review}>
              Review changes <ArrowRight />
            </Button>
          </div>
        </div>
      ) : (
        <div className="panel empty">
          <BookOpen />
          <h2>No matching skills</h2>
          <Button className="secondary" onClick={() => setSearch('')}>
            Clear filter
          </Button>
        </div>
      )}
    </div>
  )
}
