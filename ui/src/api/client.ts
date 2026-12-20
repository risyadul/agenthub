import type { Doctor, Overview, Session } from './generated'

const storageKey = 'agenthub.session'
export const hasSession = () => !!sessionStorage.getItem(storageKey)

export class TooLarge extends Error {}
export class StoreBusy extends Error {}

async function request(path: string, body?: object, method = body ? 'POST' : 'GET') {
  const token = sessionStorage.getItem(storageKey)
  const response = await fetch('/api/v1/' + path, {
    method,
    credentials: 'omit',
    redirect: 'error',
    keepalive: path === 'auth/close',
    headers: {
      ...(body && { 'Content-Type': 'application/json', 'X-AgentHub-CSRF': '1' }),
      ...(token && path !== 'auth/exchange' && { Authorization: 'Bearer ' + token }),
    },
    body: JSON.stringify(body),
  })
  if (response.status === 401 && token === sessionStorage.getItem(storageKey))
    sessionStorage.removeItem(storageKey)
  if (response.status === 413) throw new TooLarge()
  if (response.status === 503 || response.status === 409) throw new StoreBusy()
  if (!response.ok) throw new Error('Request failed')
  return response
}

export async function exchange(nonce: string) {
  const session: Session = await (await request('auth/exchange', { nonce })).json()
  sessionStorage.setItem(storageKey, session.session_token)
}

export async function overview(): Promise<Overview> {
  return (await request('overview')).json()
}

export async function doctor(): Promise<Doctor> {
  return (await request('doctor')).json()
}

export function registerTab(disconnected: () => void) {
  // A reload can race its predecessor's keepalive request. Give each
  // document a distinct ID, including tabs that share a storage snapshot.
  const tab = { tab_id: crypto.randomUUID() }
  const beat = () => void request('auth/heartbeat', tab).catch(disconnected)
  const close = () => void request('auth/close', tab).catch(() => {})
  const restore = (event: PageTransitionEvent) => {
    if (event.persisted) beat()
  }
  beat()
  const timer = setInterval(beat, 30_000)
  window.addEventListener('pagehide', close)
  window.addEventListener('pageshow', restore)
  return () => {
    clearInterval(timer)
    window.removeEventListener('pagehide', close)
    window.removeEventListener('pageshow', restore)
  }
}

export async function api<T = void>(path: string, method = 'GET', body?: object): Promise<T> {
  return (await request(path, body, method)).json()
}
