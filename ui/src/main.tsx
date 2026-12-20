import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Brand } from './Art'
import { Dashboard } from './Overview'
import { exchange, hasSession, overview, registerTab, StoreBusy } from './api/client'
import type { Overview } from './api/generated'
import './index.css'

const nonce = new URLSearchParams(location.hash.slice(1)).get('nonce')
if (location.hash) history.replaceState(null, '', location.pathname + location.search)

function App() {
  const [dark, setDark] = useState(() => sessionStorage.getItem('theme') === 'dark')
  const [data, setData] = useState<Overview>()
  const [message, setMessage] = useState('')
  const [busy, setBusy] = useState(true)
  useLayoutEffect(() => {
    document.documentElement.classList.toggle('dark', dark)
    sessionStorage.setItem('theme', dark ? 'dark' : 'light')
  }, [dark])

  // The authenticated document owns the tab, independently of whether
  // its current snapshot has loaded. Register before starting the read.
  const unregister = useRef<(() => void) | undefined>(undefined)
  function disconnect() {
    unregister.current?.()
    unregister.current = undefined
  }

  async function load(code?: string | null, afterEject = false) {
    setBusy(true)
    setMessage('')
    try {
      if (code) await exchange(code.trim())
      if (hasSession()) {
        unregister.current ??= registerTab(() => {
          if (!hasSession()) disconnect()
          setMessage('Disconnected. Run agenthub ui to reconnect.')
          setData(undefined)
        })
        setData(await overview())
        return true
      } else if (afterEject) {
        disconnect()
        setData(undefined)
        setMessage('Disconnected. Run agenthub ui to reconnect.')
      }
      return false
    } catch (error) {
      // A recoverable inventory error must not unmount the committed
      // result. Expired sessions still take the reconnect path below.
      if (afterEject && hasSession()) return false
      if (!hasSession()) disconnect()
      setData(undefined)
      setMessage(
        error instanceof StoreBusy
          ? 'Another transaction is running. Retry when it finishes.'
          : hasSession()
            ? 'Could not read the configuration. Run agenthub doctor, then try again.'
            : 'The code is invalid or expired. Request a fresh code.',
      )
      return false
    } finally {
      setBusy(false)
    }
  }
  useEffect(() => {
    void load(nonce)
    return disconnect
  }, [])
  if (data)
    return (
      <Dashboard
        data={data}
        dark={dark}
        toggle={() => setDark(!dark)}
        loadInventory={(afterEject) => load(undefined, afterEject)}
      />
    )
  return (
    <main className="connect panel">
      <Brand />
      <h1>Connect this tab</h1>
      {message && <p role="alert">{message}</p>}
      {busy ? (
        <p>Connecting…</p>
      ) : hasSession() ? (
        <Button className="primary" onClick={() => void load()}>
          Retry
        </Button>
      ) : (
        <form
          onSubmit={(event) => {
            event.preventDefault()
            void load(String(new FormData(event.currentTarget).get('code')))
          }}
        >
          <p>
            Run <code>agenthub ui --print-token</code> in your terminal. Paste the code within 30
            seconds.
          </p>
          <label htmlFor="code">One-time code</label>
          <Input id="code" name="code" type="password" autoComplete="off" required />
          <Button className="primary" type="submit">
            Connect
          </Button>
        </form>
      )}
    </main>
  )
}
createRoot(document.getElementById('root')!).render(<App />)
