import test from 'node:test'
import assert from 'node:assert/strict'
import { api, StoreBusy, exchange, hasSession, overview, registerTab } from '../src/api/client.ts'

test('exchange and tab lifecycle use a port-scoped bearer and no cookies', async (t) => {
  const values = new Map()
  globalThis.sessionStorage = {
    getItem: (key) => values.get(key),
    setItem: (key, value) => values.set(key, value),
    removeItem: (key) => values.delete(key),
  }
  globalThis.window = new EventTarget()
  const calls = []
  t.mock.method(globalThis, 'fetch', async (path, options) => {
    calls.push({ path, ...options })
    return Response.json({ session_token: 'fixture' })
  })
  await exchange('one-time')
  assert(hasSession())
  assert.equal(calls[0].path, '/api/v1/auth/exchange')
  assert.deepEqual(JSON.parse(calls[0].body), { nonce: 'one-time' })
  assert.equal(calls[0].headers.Authorization, undefined)
  await overview()
  const cleanup = registerTab(() => assert.fail('unexpected disconnect'))
  try {
    window.dispatchEvent(new Event('pagehide'))
    assert.equal(calls[2].path, '/api/v1/auth/heartbeat')
    assert.equal(calls[3].path, '/api/v1/auth/close')
    assert.equal(calls[3].keepalive, true)
    assert.equal(calls[2].body, calls[3].body)
    assert.ok(JSON.parse(calls[2].body).tab_id)
    for (const call of calls) assert.equal(call.credentials, 'omit')
    for (const call of calls.slice(1)) assert.equal(call.headers.Authorization, 'Bearer fixture')
  } finally {
    cleanup()
  }
})

test('editor writes use the same session, JSON and CSRF guard and report lock conflicts', async (t) => {
  globalThis.sessionStorage = { getItem: () => 'fixture' }
  t.mock.method(globalThis, 'fetch', async (path, options) => {
    assert.equal(options.headers.Authorization, 'Bearer fixture')
    assert.equal(options.headers['Content-Type'], 'application/json')
    assert.equal(options.headers['X-AgentHub-CSRF'], '1')
    assert.equal(options.credentials, 'omit')
    assert.equal(options.redirect, 'error')
    assert.equal(path, '/api/v1/mcp')
    return new Response(null, { status: 409 })
  })
  for (const method of ['POST', 'PUT', 'PATCH', 'DELETE'])
    await assert.rejects(api('mcp', method, {}), StoreBusy)
})
