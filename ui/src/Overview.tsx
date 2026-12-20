import { useRef, useState, type ReactNode } from 'react'
import {
  ArrowRight,
  BookOpen,
  Boxes,
  CircleCheck,
  Clock3,
  FileDiff,
  LayoutGrid,
  Import,
  Unplug,
  Monitor,
  Moon,
  RefreshCw,
  Stethoscope,
  Sun,
  X,
} from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Brand, Mark, Traces } from './Art'
import type { Harness, Overview } from './api/generated'
import { McpView } from './views/McpView'
import { SkillsView } from './views/SkillsView'
import { ImportView } from './views/ImportView'
import { SyncView } from './views/SyncView'
import { EjectDialog } from './views/EjectDialog'
import { doctor } from './api/client'
import { count, groups, inventory, labels, type Group } from './inventory'

const icons = { servers: Boxes, skills: BookOpen, pending: FileDiff }
function Items({ rows, group, limit }: { rows: Harness[]; group: Group; limit?: number }) {
  const items = inventory(rows, group)
  const Icon = icons[group]
  return items.length ? (
    items.slice(0, limit).map(({ name, targets }) => (
      <div key={name} className="item">
        <i>
          <Icon />
        </i>
        <strong>{name}</strong>
        <span>{limit ? count(targets.length, 'harness') : targets.join(', ')}</span>
      </div>
    ))
  ) : (
    <p className="p-5">No {groups[group].toLowerCase()}.</p>
  )
}

export function Dashboard({
  data,
  dark,
  toggle,
  loadInventory,
}: {
  data: Overview
  dark: boolean
  toggle: () => void
  loadInventory: (afterEject?: boolean) => Promise<boolean>
}) {
  const [view, setView] = useState('Overview')
  const [version, reload] = useState(0)
  const [eject, openEject] = useState(false)
  const [stale, setStale] = useState(false)
  const refreshOnClose = useRef(false)
  async function refresh() {
    if (await loadInventory()) setStale(false)
  }
  async function refreshAfterEject() {
    const success = await loadInventory(true)
    setStale(!success)
    // A retry must only read the overview. Defer reloading the view
    // behind the modal until dismissal if the first refresh failed.
    if (!success) refreshOnClose.current = true
    else if (!refreshOnClose.current) reload((v) => v + 1)
    return success
  }
  function navigate(name: string) {
    if (name === 'Eject') {
      openEject(true)
      return
    }
    setView(name)
    window.scrollTo(0, 0)
  }
  const rows = data.initialized ? data.harnesses : []
  const affected = rows.filter((r) => r.pending.length).length
  const pending = inventory(rows, 'pending').length
  const dialog = useRef<HTMLDialogElement>(null)
  const [details, setDetails] = useState<{ title: string; body: ReactNode }>()
  function show(title: string, body: ReactNode) {
    setDetails({ title, body })
    dialog.current?.showModal()
  }
  function list(group: Group) {
    show(groups[group], <Items rows={rows} group={group} />)
  }
  async function diagnostics() {
    try {
      const result = await doctor()
      show(
        'Diagnostics',
        <>
          {result.clean && <p>No problems found.</p>}
          {result.diagnostics.map((d, i) => (
            <div className="py-3" key={i}>
              <strong>{d.source}</strong>
              <p>{d.message}</p>
            </div>
          ))}
        </>,
      )
    } catch {
      show('Diagnostics', <p>Could not load diagnostics. Refresh the dashboard to reconnect.</p>)
    }
  }
  return (
    <>
      <header>
        <div className="bar">
          <Brand />
          <nav aria-label="Dashboard">
            {Object.entries({
              Overview: LayoutGrid,
              MCP: Boxes,
              Skills: BookOpen,
              Import,
              Sync: FileDiff,
              Eject: Unplug,
            }).map(([name, Icon]) => {
              const group =
                name === 'MCP'
                  ? 'servers'
                  : name === 'Skills'
                    ? 'skills'
                    : name === 'Sync'
                      ? 'pending'
                      : null
              return (
                <button
                  key={name}
                  aria-current={name === view ? 'page' : undefined}
                  onClick={() => navigate(name)}
                >
                  <Icon />
                  {name}
                  {group && <small>{inventory(rows, group).length}</small>}
                </button>
              )
            })}
          </nav>
          <div className="tools">
            <span className="local">
              <Monitor /> Local <code>127.0.0.1</code>
            </span>
            <button
              className="theme"
              aria-label={dark ? 'Use light mode' : 'Use dark mode'}
              onClick={toggle}
            >
              {dark ? <Sun /> : <Moon />}
              <span>{dark ? 'Light' : 'Dark'} mode</span>
            </button>
          </div>
        </div>
      </header>
      <main>
        <div className="page-title between">
          <div>
            <h1>
              {{ MCP: 'MCP servers', Import: 'First-run import', Sync: 'Sync review' }[view] ??
                view}
            </h1>
            <p>
              {
                {
                  Overview: 'Managed servers and skills on this device',
                  MCP: 'Configure a connection and choose where it runs.',
                  Skills: 'Choose which harnesses can use each skill.',
                  Import: 'Review existing connections and skills before importing.',
                  Sync: 'Preview pending changes.',
                }[view]
              }
            </p>
          </div>
          <div className="flex gap-3">
            <Button
              className="secondary"
              onClick={async () => {
                await refresh()
                reload((v) => v + 1)
              }}
            >
              <RefreshCw />
              Refresh
            </Button>
            <Button className="secondary" onClick={diagnostics}>
              <Stethoscope />
              Diagnostics
            </Button>
          </div>
        </div>
        {stale && !eject && (
          <p role="alert">Inventory may be out of date. Use Refresh to reload it.</p>
        )}
        {view === 'MCP' ? (
          <McpView key={version} refresh={refresh} />
        ) : view === 'Skills' ? (
          <SkillsView key={version} refresh={refresh} />
        ) : view === 'Import' ? (
          <ImportView key={version} refresh={refresh} />
        ) : view === 'Sync' ? (
          <SyncView key={version} refresh={refresh} />
        ) : (
          <>
            <section className="banner">
              <Traces />
              <h2>
                {!data.initialized
                  ? 'Set up AgentHub'
                  : !rows.length
                    ? 'No harnesses enabled'
                    : pending
                      ? count(pending, 'pending change')
                      : 'No pending changes'}
              </h2>
              <p>
                {!data.initialized ? (
                  <>Import existing servers and skills, or add your first MCP server.</>
                ) : !rows.length ? (
                  'Choose harnesses in hub.toml, then refresh.'
                ) : pending ? (
                  'Review updates for ' +
                  affected +
                  (affected === 1 ? ' harness' : ' harnesses') +
                  ' before syncing.'
                ) : (
                  'Your managed servers are up to date.'
                )}
              </p>
              {!data.initialized && (
                <Button className="primary" onClick={() => navigate('Import')}>
                  Review import <ArrowRight />
                </Button>
              )}
              {rows.length > 0 && (
                <Button className="primary" onClick={() => navigate('Sync')}>
                  {pending ? 'Review changes' : 'View sync status'}
                  <ArrowRight />
                </Button>
              )}
            </section>
            {rows.length > 0 && (
              <>
                <section className="harnesses">
                  <h2>
                    Harnesses <small>{rows.length}</small>
                  </h2>
                  <div className="panel">
                    {rows.map((row) => (
                      <button
                        className="harness"
                        key={row.id}
                        onClick={() =>
                          show(
                            labels[row.id] + ' assignments',
                            <>
                              {(['servers', 'skills', 'pending'] as const).map((group) => (
                                <section key={group}>
                                  <h3>{groups[group]}</h3>
                                  <Items group={group} rows={[row]} />
                                </section>
                              ))}
                            </>,
                          )
                        }
                      >
                        <span className="flex items-center gap-3">
                          <Mark index={Object.keys(labels).indexOf(row.id)} />
                          <strong>{labels[row.id]}</strong>
                        </span>
                        <span>{count(row.servers.length, 'server')}</span>
                        <span>{count(row.skills.length, 'skill')}</span>
                        {row.pending.length ? (
                          <span className="status waiting">
                            <Clock3 />
                            {row.pending.length} pending
                          </span>
                        ) : (
                          <span className="status">
                            <CircleCheck />
                            In sync
                          </span>
                        )}
                        <ArrowRight className="more" />
                      </button>
                    ))}
                  </div>
                </section>
                <div className="inventory">
                  {(['servers', 'skills'] as const).map((group) => (
                    <section key={group}>
                      <div className="between">
                        <h2>
                          {groups[group]} <small>{inventory(rows, group).length}</small>
                        </h2>
                        <button
                          className="text-action"
                          onClick={() => list(group)}
                          aria-label={'View all ' + groups[group]}
                        >
                          View all
                          <ArrowRight />
                        </button>
                      </div>
                      <div className="panel">
                        <Items rows={rows} group={group} limit={3} />
                      </div>
                    </section>
                  ))}
                </div>
              </>
            )}
          </>
        )}
      </main>
      {eject && (
        <EjectDialog
          close={() => {
            openEject(false)
            if (refreshOnClose.current) {
              refreshOnClose.current = false
              reload((v) => v + 1)
            }
          }}
          refresh={refreshAfterEject}
        />
      )}
      <dialog ref={dialog} className="popup" aria-labelledby="title">
        <div className="between">
          <h2 id="title">{details?.title}</h2>
          <Button className="secondary" aria-label="Close" onClick={() => dialog.current?.close()}>
            <X />
          </Button>
        </div>
        {details?.body}
      </dialog>
    </>
  )
}
