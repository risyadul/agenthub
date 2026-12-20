import { useLayoutEffect, useState } from 'react'
import { createRoot } from 'react-dom/client'
import {
  ArrowLeft,
  BookOpen,
  Download,
  Unplug,
  Boxes,
  FileDiff,
  LayoutGrid,
  Monitor,
  Moon,
  Plus,
  Sun,
} from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Brand, Hills } from './Art'
import { ChangeRows, Docket, Harnesses, Inventory, Matrix, Relay } from './Overview'
import { ServerForm } from './ServerForm'
import {
  changeList,
  harnesses,
  inventory,
  isServer,
  overview,
  pending,
  servers,
  skills,
  versions,
} from './data'
import { Skills } from './Skills'
import { SyncReview } from './SyncReview'
import { ImportSetup } from './ImportSetup'
import { Eject } from './Eject'
import { initialServers, initialSkills, skillChanges, policy } from './relayData'
import './index.css'
import './workflows.css'

const screens = [
  { id: 'overview', label: overview, icon: LayoutGrid, description: 'Last synced 12 minutes ago' },
  { id: 'add', label: 'Add MCP server', icon: Boxes, description: '' },
  {
    id: 'skills',
    label: skills,
    icon: BookOpen,
    description: 'Set policies once per skill, then choose which harnesses receive it.',
  },
  {
    id: 'sync',
    label: 'Sync review',
    icon: FileDiff,
    description: 'Inspect the changes for each harness before syncing.',
  },
  {
    id: 'import',
    label: 'First-run import',
    icon: Download,
    description: 'Choose which existing servers and skills AgentHub should manage.',
  },
]

const params = new URLSearchParams(location.search)
const directions = ['Relay', 'Folio', 'Matrix']
const standalone = import.meta.env.MODE === 'mockup'

function App() {
  const [style, setStyle] = useState(
    directions.find((s) => s.toLowerCase() === params.get('direction'))?.toLowerCase() ?? 'relay',
  )
  const [dark, setDark] = useState(params.get('theme') === 'dark')
  useLayoutEffect(() => {
    document.documentElement.className = dark ? style + ' dark' : style
  }, [style, dark])
  const relay = style === 'relay'
  const folio = style === 'folio'
  const [route, setRoute] = useState(params.get('screen') || 'overview')
  const screen = screens.find((s) => s.id === route && (relay || s.id === 'add')) ?? screens[0]
  const adding = screen.id === 'add'
  const [ejectOpen, setEjectOpen] = useState(relay && route === 'eject')
  const [syncedServers, setSyncedServers] = useState(initialServers)
  const [managed, setManaged] = useState(inventory)
  const [queue, setQueue] = useState(
    changeList.filter((c) => inventory.some((x) => isServer(x) && x.name === c.name)),
  )
  const [baseline, setBaseline] = useState(initialSkills)
  const [applied, setApplied] = useState<number[]>([])
  const [synced, setSynced] = useState(false)
  const [examples, setExamples] = useState(inventory)
  const [sampleChanges, setSampleChanges] = useState(changeList)
  const items = relay ? managed : examples
  const changes = relay ? [...queue, ...skillChanges(managed, baseline)] : sampleChanges
  const [modal, open] = useState('')
  const harness = harnesses.indexOf(modal)
  const title = screen.label
  const props = { items, changes, open }
  const counts = [
    0,
    items.filter(isServer).length,
    items.filter((i) => !isServer(i)).length,
    changes.length,
  ]
  function navigate(id: string, night = dark) {
    setRoute(id)
    setDark(night)
    if (!standalone) {
      params.set('theme', night ? 'dark' : 'light')
      params.set('screen', id)
      history.replaceState(null, '', '?' + params)
    }
    if (id !== route) {
      window.scrollTo(0, 0)
      requestAnimationFrame(() => document.querySelector('h1')?.focus())
    }
  }
  const home = () => navigate('overview')
  const review = () => navigate('sync')
  function stage(added: typeof inventory, action: string) {
    const additions = added
      .filter(isServer)
      .map((item) => ({ name: item.name, targets: item.targets, action }))
    if (relay) {
      setManaged([...added, ...managed])
      setQueue([...additions, ...queue])
      review()
    } else {
      setExamples([...added, ...examples])
      setSampleChanges([...additions, ...sampleChanges])
      home()
      open(pending)
    }
  }
  const theme = (
    <button
      className="theme"
      aria-label={dark ? 'Use light mode' : 'Use dark mode'}
      onClick={() => navigate(route, !dark)}
    >
      {dark ? <Sun /> : <Moon />}
      {relay && <span>{dark ? 'Light' : 'Dark'} mode</span>}
    </button>
  )
  const local = (
    <span className="local">
      <Monitor />
      Local <code>127.0.0.1</code>
    </span>
  )
  const navigation = relay ? (
    <nav aria-label="Relay screens">
      {screens.map(({ id, label, icon: Icon }, i) => (
        <button
          key={id}
          aria-current={screen.id === id ? 'page' : undefined}
          onClick={() => navigate(id)}
        >
          <Icon />
          {label}
          {(id === 'skills' || id === 'sync') && <small aria-hidden="true">{counts[i]}</small>}
        </button>
      ))}
    </nav>
  ) : (
    <nav>
      {[overview, servers, skills, pending].map((label, i) => (
        <button
          key={label}
          aria-current={i === Number(adding) ? 'page' : undefined}
          onClick={() => (i === 0 ? home() : open(label))}
        >
          {label}
        </button>
      ))}
    </nav>
  )
  return (
    <>
      <title>{title + ' · AgentHub'}</title>
      {standalone && (
        <div className="directions" role="group" aria-label="Mockup direction">
          {directions.map((name) => (
            <button
              key={name}
              aria-pressed={style === name.toLowerCase()}
              onClick={() => setStyle(name.toLowerCase())}
            >
              {name}
            </button>
          ))}
        </div>
      )}
      <header>
        <div className="bar">
          <Brand style={style} />
          {navigation}
          <div className="tools">
            {style !== 'matrix' && local}
            {theme}
          </div>
        </div>
      </header>
      <main>
        {adding && (
          <button className="back text-action" onClick={home}>
            <ArrowLeft />
            Overview
          </button>
        )}
        <div className="page-title between">
          <div>
            <h1 tabIndex={-1}>{title}</h1>
            {!adding && !folio && (
              <p>
                {style === 'matrix'
                  ? '3 harnesses  /  ' + counts[1] + ' servers  /  ' + counts[2] + ' skills'
                  : synced && screen.id === 'overview'
                    ? 'Last synced just now'
                    : screen.description}
              </p>
            )}
          </div>
          {folio && <Hills />}
          {screen.id === 'overview' && (
            <div className="page-actions flex gap-3">
              {relay && (
                <Button className="secondary" onClick={() => setEjectOpen(true)}>
                  <Unplug />
                  Eject servers
                </Button>
              )}
              <Button className={relay ? 'secondary' : 'primary'} onClick={() => navigate('add')}>
                <Plus />
                Add MCP server
              </Button>
            </div>
          )}
        </div>
        {adding ? (
          <ServerForm
            style={style}
            items={items}
            cancel={home}
            save={(item) => stage([item], relay ? 'Create server' : 'Add server')}
          />
        ) : screen.id === 'skills' ? (
          <Skills
            skills={managed.filter((x) => !isServer(x))}
            changes={changes}
            update={(item) =>
              setManaged(managed.map((x) => (x.name === item.name && !isServer(x) ? item : x)))
            }
            review={review}
          />
        ) : screen.id === 'sync' ? (
          <SyncReview
            items={items}
            changes={changes}
            baseline={baseline}
            applied={applied}
            apply={(next, reload) => {
              setManaged(next)
              setSyncedServers(next.filter(isServer))
              setBaseline(next.filter((x) => !isServer(x)))
              setQueue([])
              setApplied(reload)
              setSynced(true)
            }}
            done={home}
          />
        ) : screen.id === 'import' ? (
          <ImportSetup
            items={managed}
            adopt={(selected) => stage(selected, 'Adopt server')}
            skip={home}
          />
        ) : relay ? (
          <Relay
            {...props}
            open={(label) =>
              label === pending ? review() : label === skills ? navigate('skills') : open(label)
            }
          />
        ) : folio ? (
          <div className="columns">
            <div>
              <Harnesses {...props} />
              <Inventory {...props} />
            </div>
            <Docket {...props} />
          </div>
        ) : (
          <Matrix {...props} />
        )}
      </main>
      {relay && (
        <Dialog open={ejectOpen} onOpenChange={setEjectOpen}>
          <DialogContent className="popup eject-modal">
            <DialogTitle>Eject servers</DialogTitle>
            <DialogDescription>
              Restore only synced entries to native harness files. Pending assignments and unmanaged
              entries won’t be written.
            </DialogDescription>
            <Eject
              servers={syncedServers}
              cancel={() => setEjectOpen(false)}
              eject={(selected) => {
                const names = new Set(selected.map((x) => x.name))
                setSyncedServers(syncedServers.filter((item) => !names.has(item.name)))
                setManaged(managed.filter((item) => !isServer(item) || !names.has(item.name)))
                setQueue(queue.filter((c) => !names.has(c.name)))
              }}
            />
          </DialogContent>
        </Dialog>
      )}
      <Dialog
        open={!!modal}
        onOpenChange={(value) => {
          if (!value) open('')
        }}
      >
        <DialogContent className="popup">
          <DialogTitle>{modal}</DialogTitle>
          <DialogDescription>
            {modal === pending
              ? 'Planned updates only. This demo never applies changes.'
              : harness >= 0
                ? 'Version ' + versions[harness] + ' · Target configuration'
                : 'Target harnesses after sync'}
          </DialogDescription>
          <div>
            {modal === servers && !counts[1] && <p>No managed servers. Add one from Overview.</p>}
            {modal === pending ? (
              <ChangeRows changes={changes} />
            ) : (
              items
                .filter((x) =>
                  harness >= 0 ? x.targets.includes(harness) : isServer(x) === (modal === servers),
                )
                .map((item) => (
                  <div key={item.name + item.kind} className="item">
                    <item.icon />
                    <strong>{harness === 0 && item.alias ? item.alias : item.name}</strong>
                    <span>
                      {harness >= 0
                        ? isServer(item)
                          ? item.kind
                          : policy(item, harness)
                        : item.targets.map((i) => harnesses[i]).join(', ')}
                    </span>
                  </div>
                ))
            )}
          </div>
        </DialogContent>
      </Dialog>
    </>
  )
}
createRoot(document.getElementById('root')!).render(<App />)
