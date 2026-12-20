import { useState } from 'react'
import {
  AlertTriangle,
  Check,
  CircleCheck,
  FileCode2,
  LockKeyhole,
  RefreshCw,
  ShieldCheck,
} from 'lucide-react'
import { NativeSelect } from '@/components/ui/native-select'
import { Button } from '@/components/ui/button'
import { Mark } from './Art'
import { harnesses, isServer, type Item, type Change } from './data'
import { Input } from '@/components/ui/input'
import { policy, restart, hidden, warnings } from './relayData'

const files = ['.claude.json', 'config.toml', 'mcp_config.json']
const mask = '<REDACTED>'
const json = JSON.stringify
const isSkillChange = (c: Change) => c.action === 'Update policy' || c.action === 'Adopt skill'

function serverLines(item: Item, i: number, name: string) {
  const url = item.endpoint ?? 'https://' + item.name + '.example/mcp'
  const dataDir = '/opt/AgentHub Demo/data'
  const helper = `agenthub mcp-headers ${item.name} --data-dir "${dataDir}"`
  const command = item.secretKey ? 'agenthub' : (item.command ?? item.name)
  const args = item.secretKey ? ['run-mcp', item.name, '--data-dir', dataDir] : (item.args ?? [])
  if (i === 1) {
    return [
      '[mcp_servers.' + name + ']',
      ...(item.kind === 'HTTP'
        ? [
            'url = ' + json(url),
            ...(item.secretKey ? ['http_headers_helper = ' + json(helper)] : []),
          ]
        : ['command = ' + json(command), ...(args.length ? ['args = ' + json(args)] : [])]),
    ]
  }
  const entry =
    item.kind === 'HTTP'
      ? i === 2
        ? { serverUrl: url }
        : { type: 'http', url, ...(item.secretKey ? { headersHelper: helper } : {}) }
      : { command, ...(args.length ? { args } : {}) }
  return (json(name) + ': ' + json(entry, null, 2)).split('\n')
}

function skillLine(item: Item | undefined, i: number) {
  if (!item || !item.targets.includes(i)) return []
  const manual = policy(item, i) === 'Manual only'
  const hide = hidden(item, i)
  return [
    ...(item.source ? ['Keep the ' + item.source + ' copy of SKILL.md'] : []),
    'Link skills/' +
      item.name +
      ' → ' +
      (item.external ? 'external/' : '~/.config/agenthub/skills/') +
      item.name,
    ...(item.external
      ? []
      : i === 1
        ? ['policy:', '  allow_implicit_invocation: ' + !manual]
        : i === 2
          ? ['disable-slash-command: ' + hide]
          : ['disable-model-invocation: ' + manual, 'user-invocable: ' + !hide]),
  ]
}

type Props = {
  items: Item[]
  changes: Change[]
  baseline: Item[]
  applied: number[]
  apply: (items: Item[], reload: number[]) => void
  done: () => void
}

export function SyncReview({ items, changes, baseline, applied, apply, done }: Props) {
  const [index, choose] = useState(changes[0]?.targets[0] ?? 0)
  const [decision, resolve] = useState('')
  const collision = changes.some(
    (c) => c.name === 'atlas-db' && c.action === 'Add server' && c.targets.includes(0),
  )
  const affected = changes.filter(
    (c) => !(collision && decision === 'skip' && c.name === 'atlas-db' && !isSkillChange(c)),
  )
  const here = affected.filter((c) => c.targets.includes(index))
  const [alias, setAlias] = useState('atlas-hub')
  const validAlias = /^[a-zA-Z0-9_-]{1,64}$/.test(alias)
  const aliasConflict =
    decision === 'rename' &&
    (!validAlias ||
      items.some(
        (x) =>
          isServer(x) &&
          x.targets.includes(0) &&
          [x.name, x.alias].some((s) => s?.toLowerCase() === alias.toLowerCase()),
      ))
  const notes = [
    ...new Set(
      items
        .filter(
          (x) =>
            !isServer(x) &&
            (!x.external || changes.some((c) => c.name === x.name && isSkillChange(c))),
        )
        .flatMap(warnings),
    ),
  ]
  const blocked = collision && (!decision || aliasConflict)
  const reload = harnesses.flatMap((_, i) =>
    affected.some((c) => !isSkillChange(c) && c.targets.includes(i)) ? [i] : [],
  )
  function commit() {
    const next = items.map((item) => {
      if (!collision || item.name !== 'atlas-db' || !isServer(item)) return item
      if (decision === 'skip') return { ...item, targets: item.targets.filter((i) => i !== 0) }
      return decision === 'rename' ? { ...item, alias } : item
    })
    apply(next, reload)
  }
  return (
    <div className="stack">
      <div className="review-tabs" role="group" aria-label="Harness to review">
        {harnesses.map((name, i) => (
          <button key={name} aria-pressed={index === i} onClick={() => choose(i)}>
            <Mark index={i} />
            {name}
            <small>{affected.filter((c) => c.targets.includes(i)).length}</small>
          </button>
        ))}
      </div>
      {collision && (
        <div className="conflict">
          <AlertTriangle />
          <div>
            <strong>Claude Code already has atlas-db</strong>
            <p>
              {aliasConflict
                ? validAlias
                  ? 'This name is taken on Claude Code. Enter another alias.'
                  : 'Use 1–64 letters, digits, hyphens or underscores.'
                : decision === 'takeover'
                  ? 'Replace the native entry and move its token to the local 0600 secret store.'
                  : decision === 'rename'
                    ? 'Keep the existing entry and add the new server under an alias.'
                    : decision === 'skip'
                      ? 'Keep the native entry and exclude Claude Code from atlas-db.'
                      : 'Choose how to handle the existing server before applying sync.'}
            </p>
          </div>
          <NativeSelect
            aria-label="Resolve atlas-db conflict"
            value={decision}
            onChange={(e) => resolve(e.target.value)}
          >
            <option value="">Choose action</option>
            <option value="rename">Rename on Claude Code</option>
            <option value="takeover">Take over</option>
            <option value="skip">Exclude Claude Code</option>
          </NativeSelect>
          {decision === 'rename' && (
            <label className="alias">
              Claude Code alias
              <Input
                value={alias}
                aria-invalid={aliasConflict}
                maxLength={64}
                onChange={(e) => setAlias(e.target.value)}
              />
            </label>
          )}
        </div>
      )}
      {notes.map((note) => (
        <p key={note} className="warning">
          {note}
        </p>
      ))}
      {here.length ? (
        <section className="panel diffs">
          <div className="between">
            <h2>
              Proposed writes <small>{here.length}</small>
            </h2>
            <p>
              <LockKeyhole />
              Secrets redacted
            </p>
          </div>
          {here.map((c) => {
            const skill = isSkillChange(c)
            const item = items.find((x) => x.name === c.name && isServer(x) !== skill)!
            const before = baseline.find((x) => x.name === item.name)
            const conflict = collision && !skill && item.name === 'atlas-db' && index === 0
            const conflictBlocked = conflict && aliasConflict
            const name = conflict && decision === 'rename' && !aliasConflict ? alias : item.name
            const old = skill
              ? skillLine(before, index)
              : c.action === 'Move Authorization header to local 0600 store'
                ? index === 0
                  ? [
                      '"orbit-issues": { "type": "http", "url": "https://orbit-issues.example/mcp",',
                      '  "headers": { "Authorization": "' + mask + '" } }',
                    ]
                  : [
                      '[mcp_servers.orbit-issues]',
                      'url = "https://orbit-issues.example/mcp"',
                      'http_headers = { Authorization = "' + mask + '" }',
                    ]
                : conflict && decision === 'takeover'
                  ? ['"atlas-db": { "command": "atlas-local", "env": { "TOKEN": "' + mask + '" } }']
                  : []
            const next = skill ? skillLine(item, index) : serverLines(item, index, name)
            let common = 0
            while (common < old.length && old[common] === next[common]) common++
            let suffix = 0
            while (
              suffix < Math.min(old.length, next.length) - common &&
              old.at(-1 - suffix) === next.at(-1 - suffix)
            )
              suffix++
            const lines = [
              ...old.slice(0, common).map((line) => '  ' + line),
              ...old.slice(common, old.length - suffix).map((line) => '- ' + line),
              ...next.slice(common, next.length - suffix).map((line) => '+ ' + line),
              ...next.slice(next.length - suffix).map((line) => '  ' + line),
            ]
            return (
              <article key={c.action + c.name}>
                <div className="file-title">
                  <FileCode2 />
                  <strong>{name}</strong>
                  <code>
                    {skill
                      ? 'skills/' + name + '/' + (index === 1 ? 'agents/openai.yaml' : 'SKILL.md')
                      : files[index] +
                        (conflictBlocked ? ' · blocked' : index === 1 ? '' : ' · mcpServers')}
                  </code>
                </div>
                {conflictBlocked ? (
                  <p className="binding">
                    Blocked until you enter an unused valid alias for Claude Code above.
                  </p>
                ) : (
                  <>
                    {c.action === 'Move Authorization header to local 0600 store' && (
                      <p className="binding">
                        Move the Authorization header to the local 0600 secret store
                        (&lt;data_dir&gt;/secrets.json).
                      </p>
                    )}
                    {item.secretKey && (
                      <p className="binding">
                        <LockKeyhole />
                        <span>
                          {item.secretKey} = <span className="redacted">{mask}</span> · secret://
                          {item.name}/{item.secretKey} (local 0600 store)
                        </span>
                      </p>
                    )}
                    <pre>
                      {lines.map((line, j) => (
                        <span
                          className={
                            line.startsWith('+')
                              ? 'addition'
                              : line.startsWith('-')
                                ? 'removal'
                                : ''
                          }
                          key={j}
                        >
                          <b>{line[0]}</b>
                          <span
                            style={{
                              paddingInlineStart:
                                line.slice(2).length - line.slice(2).trimStart().length + 'ch',
                            }}
                          >
                            {line
                              .slice(2)
                              .trimStart()
                              .split(/(\s+)/)
                              .map((part, k) =>
                                part.trim() ? (
                                  <span className="diff-token" key={k}>
                                    {part}
                                  </span>
                                ) : (
                                  part
                                ),
                              )}
                          </span>
                        </span>
                      ))}
                    </pre>
                  </>
                )}
              </article>
            )
          })}
        </section>
      ) : (
        <section className="panel empty">
          <CircleCheck />
          <h2>{harnesses[index]} is up to date</h2>
          <p>No changes to write for this harness.</p>
        </section>
      )}
      {changes.length ? (
        <div className="between flow-actions">
          <p>
            <ShieldCheck />
            Demo only. Sync applies pending changes across all harnesses.
          </p>
          <Button className="primary" disabled={blocked} onClick={commit}>
            <RefreshCw />
            Apply sync ({affected.length})
          </Button>
        </div>
      ) : (
        <>
          {applied.length > 0 && (
            <div className="guide">
              <RefreshCw />
              <div>
                <strong>Restart to load server changes</strong>
                {applied.map((i) => (
                  <p key={i}>
                    {harnesses[i]} · {restart[i]}
                  </p>
                ))}
              </div>
            </div>
          )}
          <Button className="primary justify-self-end" onClick={done}>
            <Check />
            Back to overview
          </Button>
        </>
      )}
    </div>
  )
}
