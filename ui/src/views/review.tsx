import { useEffect, useState } from 'react'
import { RefreshCw } from 'lucide-react'
import { api } from '../api/client'
import type { Review } from '../api/generated'
import { labels } from '../inventory'
import { failure } from './shared'

// Never enable a write using a preview for a different set of options.
// Keep the previous inventory mounted while the next preview is in flight.
export function usePreview(path: string, options: object) {
  const [version, bump] = useState(0)
  const body = JSON.stringify(options)
  const key = version + body
  const [last, set] = useState<{ key: string; data?: Review; error?: string }>()
  useEffect(() => {
    let active = true
    const timer = setTimeout(() => {
      api<Review>(path, 'POST', JSON.parse(body))
        .then((data) => {
          if (active) set({ key, data })
        })
        .catch((e) => {
          if (active) set((previous) => ({ key, data: previous?.data, error: failure(e) }))
        })
    }, 120)
    return () => {
      active = false
      clearTimeout(timer)
    }
  }, [path, key, body])
  const ready = last?.key === key
  return {
    reload: () => bump((v) => v + 1),
    data: last?.data,
    current: ready && !last.error ? last.data : undefined,
    status: !ready ? (
      <p role="status">Preparing preview…</p>
    ) : last.error ? (
      <p role="alert">{last.error}</p>
    ) : null,
  }
}

export function Diff({ text }: { text: string }) {
  return (
    <pre className="patch">
      {text
        .trimEnd()
        .split('\n')
        .map((line, i) => (
          <span
            key={i}
            className={
              i < 2 || line.startsWith('@@')
                ? 'context'
                : line.startsWith('+')
                  ? 'added'
                  : line.startsWith('-')
                    ? 'removed'
                    : ''
            }
          >
            {line}
            {'\n'}
          </span>
        ))}
    </pre>
  )
}

export function Result({ data, title }: { data: Review; title: string }) {
  const restart = data.harnesses.filter((h) => h.restart)
  return (
    <section className="guide" role="status">
      <RefreshCw />
      <div>
        <strong>{title}</strong>
        {!!restart.length && <h3>Restart to load server changes</h3>}
        {restart.map((h) => (
          <p key={h.id}>
            {labels[h.id]} · {h.restart}
          </p>
        ))}
        {data.notices.map((note) => (
          <p key={note}>{note}</p>
        ))}
        {data.transactions.map((id) => (
          <code key={id} className="block">
            Transaction {id}
          </code>
        ))}
      </div>
    </section>
  )
}
