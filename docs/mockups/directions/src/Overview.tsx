import { useState } from 'react'
import {
  ArrowRight,
  Check,
  CircleCheck,
  Clock3,
  FileDiff,
  Minus,
  Plus,
  Search,
  Unplug,
} from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Mark, Traces } from './Art'
import {
  harnesses,
  isServer,
  pending,
  recipients,
  servers,
  skills,
  versions,
  type Change,
  type Item,
} from './data'

type Props = {
  items: Item[]
  changes: Change[]
  open: (title: string) => void
}

function Status({ changes, index }: { changes: Change[]; index: number }) {
  const count = changes.filter((c) => c.targets.includes(index)).length
  return (
    <span className={`status ${count ? 'waiting' : ''}`}>
      {count ? <Clock3 /> : <CircleCheck />}
      {count ? count + ' pending' : 'In sync'}
    </span>
  )
}

export function Harnesses({ items, changes, open }: Props) {
  return (
    <section className="harnesses">
      <h2>
        Harnesses <small>{harnesses.length}</small>
      </h2>
      <div className="panel">
        {harnesses.map((name, i) => {
          const active = items.filter((x) => x.targets.includes(i))
          const count = active.filter(isServer).length
          return (
            <button className="harness" key={name} onClick={() => open(name)}>
              <span className="flex items-center gap-3">
                <Mark index={i} />
                <strong>{name}</strong>
                <code>v{versions[i]}</code>
              </span>
              <span>{count} servers</span>
              <span>{active.length - count} skills</span>
              <Status changes={changes} index={i} />
              <ArrowRight className="more" />
            </button>
          )
        })}
      </div>
    </section>
  )
}

export function Inventory({ items, open }: Pick<Props, 'items' | 'open'>) {
  return (
    <div className="inventory">
      {[servers, skills].map((group) => {
        const rows = items.filter((x) => isServer(x) === (group === servers))
        return (
          <section key={group}>
            <div className="between">
              <h2>
                {group} <small>{rows.length}</small>
              </h2>
              <button
                className="text-action"
                aria-label={`View all ${group}`}
                onClick={() => open(group)}
              >
                View all <ArrowRight />
              </button>
            </div>
            <div className="panel">
              {rows.length === 0 && (
                <p className="p-5">
                  {group === servers
                    ? 'No managed servers. Add one to get started.'
                    : 'No managed skills. Import a skill to get started.'}
                </p>
              )}
              {rows.slice(0, 3).map((item) => (
                <div className="item" key={item.name}>
                  <i>
                    <item.icon />
                  </i>
                  <strong>{item.name}</strong>
                  <span>{item.kind}</span>
                </div>
              ))}
            </div>
          </section>
        )
      })}
    </div>
  )
}

export function Relay(props: Props) {
  const count = props.changes.length
  const affected = new Set(props.changes.flatMap((c) => c.targets)).size
  return (
    <>
      <section className="banner">
        <Traces />
        <h2>
          {count
            ? count + (count === 1 ? ' pending change' : ' pending changes')
            : 'All harnesses in sync'}
        </h2>
        <p>
          {count
            ? 'Review updates for ' +
              affected +
              (affected === 1 ? ' harness' : ' harnesses') +
              ' before syncing.'
            : 'No pending changes. Your configuration is up to date.'}
        </p>
        <Button className="primary" onClick={() => props.open(pending)}>
          {count ? 'Review changes' : 'View sync status'} <ArrowRight />
        </Button>
      </section>
      <Harnesses {...props} />
      <Inventory {...props} />
    </>
  )
}

export function ChangeRows({ changes }: Pick<Props, 'changes'>) {
  return changes.map((change) => (
    <div className="change" key={change.name}>
      <i>{change.action === 'Add server' ? <Plus /> : <FileDiff />}</i>
      <div>
        <strong>{change.name}</strong>
        <p>{change.action}</p>
        <p>{recipients(change)}</p>
      </div>
    </div>
  ))
}

export function Docket({ changes, open }: Pick<Props, 'changes' | 'open'>) {
  return (
    <aside className="docket">
      <h2>
        Pending changes <small>{changes.length}</small>
      </h2>
      <ChangeRows changes={changes} />
      <Button className="primary w-full" onClick={() => open(pending)}>
        Review changes <ArrowRight />
      </Button>
    </aside>
  )
}

export function Matrix({ items, changes, open }: Props) {
  const [query, setQuery] = useState('')
  const visible = items.filter((x) => x.name.includes(query.toLowerCase().trim()))
  return (
    <div className="columns">
      <div className="matrix-table panel">
        <div className="filter flex items-center gap-2">
          <Search />
          <Input
            type="search"
            aria-label="Filter servers and skills"
            placeholder="Filter servers and skills"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </div>
        <table>
          <thead>
            <tr>
              <th scope="col">Resource</th>
              {harnesses.map((name, i) => (
                <th scope="col" key={name}>
                  <button onClick={() => open(name)}>
                    <span className="flex items-center justify-center gap-2">
                      <Mark index={i} />
                      {name}
                    </span>
                    <Status index={i} changes={changes} />
                  </button>
                </th>
              ))}
            </tr>
          </thead>
          {[servers, skills].map((group) => {
            const rows = visible.filter((x) => isServer(x) === (group === servers))
            return (
              rows.length > 0 && (
                <tbody key={group}>
                  <tr>
                    <th colSpan={4} scope="rowgroup">
                      {group} <small>{rows.length}</small>
                    </th>
                  </tr>
                  {rows.map((item) => (
                    <tr key={item.name}>
                      <th scope="row">
                        <span className="flex gap-2 items-center">
                          <item.icon />
                          {item.name}
                          <code>{item.kind}</code>
                        </span>
                      </th>
                      {harnesses.map((name, i) => {
                        const queued = changes.some(
                          (c) => c.name === item.name && c.targets.includes(i),
                        )
                        const on = item.targets.includes(i)
                        return (
                          <td key={name}>
                            <span className={queued ? 'queued' : on ? 'on' : 'off'}>
                              {queued ? <Clock3 /> : on ? <Check /> : <Minus />}
                              <span className="sr-only">
                                {queued ? 'Pending' : on ? 'Enabled' : 'Excluded'}
                              </span>
                            </span>
                          </td>
                        )
                      })}
                    </tr>
                  ))}
                </tbody>
              )
            )
          })}
        </table>
        {!visible.length && <p className="p-8 text-center">No matches. Try another name.</p>}
        <div className="legend flex gap-5">
          <span>
            <Check /> Enabled
          </span>
          <span>
            <Clock3 /> Pending
          </span>
          <span>
            <Minus /> Excluded
          </span>
        </div>
      </div>
      <div>
        <Docket changes={changes} open={open} />
        <div className="connection flex items-center gap-3">
          <Unplug />
          Local only <code>127.0.0.1</code>
        </div>
      </div>
    </div>
  )
}
