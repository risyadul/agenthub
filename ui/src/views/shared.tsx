import { useEffect, useState } from 'react'
import { api, StoreBusy, TooLarge } from '../api/client'
import { labels } from '../inventory'
import { Mark } from '../Art'

export type Props = { refresh: () => Promise<void> }
export const ids = Object.keys(labels)
export function HarnessName({ id }: { id: string }) {
  return (
    <span className="flex items-center gap-3">
      <Mark index={ids.indexOf(id)} />
      {labels[id]}
    </span>
  )
}
export function toggle(items: string[], id: string) {
  return items.includes(id) ? items.filter((x) => x !== id) : [...items, id]
}
export function failure(e: unknown) {
  if (e instanceof TooLarge)
    return 'These choices exceed the dashboard request limit. Reduce the batch in mcp.toml and review again.'
  return e instanceof StoreBusy
    ? 'Another operation is running or the configuration changed. Refresh and try again.'
    : 'Could not complete this request. Check your settings or run agenthub doctor.'
}
export function useInventory<T>(path: string) {
  const [data, set] = useState<T>()
  const [message, error] = useState('')
  useEffect(() => {
    let active = true
    api<T>(path)
      .then((result) => {
        if (active) set(result)
      })
      .catch((e) => {
        if (active) error(failure(e))
      })
    return () => {
      active = false
    }
  }, [path])
  return {
    data,
    set,
    loading: message ? (
      <p role="alert">{message}</p>
    ) : (
      <p role="status">Reading local configuration…</p>
    ),
  }
}
