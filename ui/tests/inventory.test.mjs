import test from 'node:test'
import assert from 'node:assert/strict'
import { inventory } from '../src/inventory.ts'
test('one pending change can affect several harnesses', () => {
  const rows = [
    { id: 'claude', pending: ['docs'] },
    { id: 'codex', pending: ['docs', 'issues'] },
  ]
  assert.deepEqual(inventory(rows, 'pending'), [
    { name: 'docs', targets: ['Claude Code', 'Codex'] },
    { name: 'issues', targets: ['Codex'] },
  ])
})
test('uninitialized dashboard has empty inventory', () => {
  assert.deepEqual(inventory([], 'skills'), [])
})
