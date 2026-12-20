import { useState } from 'react'
import {
  Check,
  FileCode,
  Globe,
  KeyRound,
  LockKeyhole,
  ShieldCheck,
  SquareTerminal,
  Waypoints,
} from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Mark } from './Art'
import { splitCommand, sensitiveArgument, pluginCovers } from './stdio'
import { harnesses, type Item } from './data'

type Props = {
  style: string
  items: Item[]
  cancel: () => void
  save: (item: Item) => void
}

export function ServerForm({ style, items, cancel, save }: Props) {
  const [http, setHttp] = useState(true)
  const [name, setName] = useState('harbor-api')
  const [endpoint, setEndpoint] = useState('https://api.harbor.example/mcp')
  const [line, setLine] = useState('harbor-mcp')
  const [argumentsText, setArguments] = useState('')
  const parsed = splitCommand(line)
  const extra = splitCommand(argumentsText)
  const [command = '', ...pasted] = parsed.words
  const args = [...pasted, ...extra.words]
  const covered = style === 'relay' && pluginCovers(http, endpoint, command, args)
  const skipped = (i: number) => (i === 0 ? covered : i === 2 && http && secret)
  const [header, setHeader] = useState('Authorization')
  const [variable, setVariable] = useState('HARBOR_TOKEN')
  const [key, setKey] = http ? ([header, setHeader] as const) : ([variable, setVariable] as const)
  const [secret, setSecret] = useState(true)
  const [selected, setSelected] = useState([true, true, false])
  const targets = [0, 1, 2].filter((i) => selected[i] && !skipped(i))
  const conflict = items.some(
    (x) =>
      (x.name.toLowerCase() === name.toLowerCase() ||
        x.alias?.toLowerCase() === name.toLowerCase()) &&
      ['STDIO', 'HTTP'].includes(x.kind),
  )
  const kind = http ? 'HTTP' : 'STDIO'
  const unsafeCommand =
    !http &&
    (!command ||
      parsed.incomplete ||
      extra.incomplete ||
      [command, ...args].some(sensitiveArgument))
  const invalid = conflict || !targets.length || unsafeCommand
  const validName = /^[\w-]{1,64}$/.test(name)
  const validKey = /^[\w-]+$/.test(key)
  const targetNames = targets.map((i) => harnesses[i])
  const transport = (
    <fieldset className="transport">
      <legend>Transport</legend>
      <div className="flex">
        {[true, false].map((remote) => (
          <Button
            type="button"
            key={String(remote)}
            aria-pressed={remote === http}
            onClick={() => setHttp(remote)}
          >
            {remote ? <Globe /> : <SquareTerminal />}
            {remote ? 'Streamable HTTP' : 'STDIO'}
          </Button>
        ))}
      </div>
    </fieldset>
  )
  const connection = (
    <section className="config panel">
      <h2>
        <Waypoints />
        Connection
      </h2>
      <label>
        Server ID
        <Input
          value={name}
          pattern="[a-zA-Z0-9_\-]+"
          maxLength={64}
          required
          onChange={(e) => setName(e.target.value)}
        />
      </label>
      {conflict && <p role="alert">This server ID is already in use.</p>}
      {transport}
      {http ? (
        <label>
          Endpoint URL
          <Input
            type="url"
            pattern="https?://[^@?#\s]+"
            required
            value={endpoint}
            onChange={(e) => setEndpoint(e.target.value)}
            title="Use HTTP or HTTPS without credentials, query or fragment"
          />
        </label>
      ) : (
        <div className="stdio-fields">
          <label>
            Command
            <Input required value={line} onChange={(e) => setLine(e.target.value)} />
          </label>
          <label>
            Arguments
            <Input
              placeholder="-y @harbor/mcp"
              value={argumentsText}
              onChange={(e) => setArguments(e.target.value)}
            />
          </label>
          <p className="note">
            Paste the full command or add space-separated arguments here. Quote values containing
            spaces.
          </p>
          {unsafeCommand && (
            <p role="alert">
              {!command || parsed.incomplete || extra.incomplete
                ? 'Enter a command and close any open quotes.'
                : 'Remove credential flags and tokens. Use a secret environment variable instead.'}
            </p>
          )}
        </div>
      )}
    </section>
  )
  const credentials = (
    <section className="config panel">
      <div className="between">
        <h2>
          <KeyRound />
          Authentication
        </h2>
        <label className="check">
          <Checkbox checked={secret} onCheckedChange={setSecret} />
          Use secret
        </label>
      </div>
      {secret && (
        <>
          <div className="credential">
            <label>
              {http ? 'Header name' : 'Variable name'}
              <Input
                required
                value={key}
                pattern="[a-zA-Z0-9_\-]+"
                onChange={(e) => setKey(e.target.value)}
              />
            </label>
            <label>
              Secret value
              <Input
                required
                key={kind}
                type="password"
                autoComplete="new-password"
                placeholder="Enter a test token"
              />
            </label>
          </div>
          <p className="note">
            <LockKeyhole />
            Stored in the local 0600 secret store (outside Git). Only a secret:// reference goes
            into mcp.toml.
          </p>
        </>
      )}
    </section>
  )
  const access = (
    <section className="config panel access">
      <h2>
        Target harnesses <small>{targets.length} of 3</small>
      </h2>
      {harnesses.map((title, i) => {
        const disabled = skipped(i)
        return (
          <label className="target" key={title}>
            <Mark index={i} />
            {title}
            {disabled && <span>Skipped</span>}
            <Checkbox
              checked={targets.includes(i)}
              disabled={disabled}
              onCheckedChange={(value) =>
                setSelected(selected.map((v, j) => (i === j ? value : v)))
              }
            />
          </label>
        )
      })}
      {covered && (
        <p className="warning" role="status">
          <strong>Covered by plugin</strong> · Claude Code is excluded because the lens-kit plugin
          already provides this endpoint.{' '}
          {secret && !http
            ? 'Wrapping the command with agenthub run-mcp would start both copies.'
            : 'Keep the plugin connection to avoid a duplicate.'}
        </p>
      )}
      {http && secret && (
        <p className="warning">
          AgentHub skips this server on Antigravity in v0.1 to avoid writing plaintext secrets to
          disk/.bak; bridge-http is planned for v0.2. Native per-harness OAuth works on all three
          harnesses in v0.1, with centralized OAuth planned for v0.2.
        </p>
      )}
      {!targets.length && <p role="alert">Select at least one harness.</p>}
    </section>
  )
  const summary = (
    <aside className="summary">
      {style === 'matrix' ? (
        <>
          <h2>
            <FileCode />
            mcp.toml <small>Preview</small>
          </h2>
          <pre>
            <b>[servers.{validName ? name : '…'}]</b>
            {'\n'}transport = "{kind.toLowerCase()}"{'\n'}
            targets = {JSON.stringify(targetNames)}
            {'\n\n'}
            {secret && (
              <>
                <b>
                  [servers.{validName ? name : '…'}.{http ? 'secret_headers' : 'secret_env'}]
                </b>
                {'\n'}
                {validKey ? key : '…'} = "&lt;REDACTED&gt;"
              </>
            )}
          </pre>
        </>
      ) : (
        <>
          <h2>
            <ShieldCheck />
            Before sync
          </h2>
          <p>
            Saving adds <strong>{validName ? name : 'this server'}</strong> to pending changes.
            Review the diff before updating {targetNames.join(' and ') || 'your harnesses'}.
          </p>
        </>
      )}
      <p>Demo only. Use fake credentials. Nothing is written to disk.</p>
    </aside>
  )
  return (
    <form
      onSubmit={(e) => {
        e.preventDefault()
        if (!invalid)
          save({
            name,
            kind,
            targets,
            icon: http ? Globe : SquareTerminal,
            secretKey: secret ? key : undefined,
            endpoint: http ? endpoint : undefined,
            command: http ? undefined : command,
            args: http ? undefined : args,
          })
      }}
    >
      <div className="fields">
        {connection}
        {credentials}
        {style !== 'relay' && access}
      </div>
      <div className="side">
        {style === 'relay' && access}
        {summary}
      </div>
      <div className="actions flex justify-end gap-3">
        <Button type="button" className="secondary" onClick={cancel}>
          Cancel
        </Button>
        <Button type="submit" className="primary" disabled={invalid}>
          <Check />
          Save server
        </Button>
      </div>
    </form>
  )
}
