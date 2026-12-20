import type { Harness } from './api/generated'

export const groups = { servers: 'MCP servers', skills: 'Skills', pending: 'Pending changes' }
export type Group = keyof typeof groups
export const labels: Record<string, string> = {
  claude: 'Claude Code',
  codex: 'Codex',
  antigravity: 'Antigravity',
}

export function inventory(rows: Harness[], group: Group) {
  const items = new Map<string, string[]>()
  for (const row of rows) {
    for (const name of row[group]) {
      const targets = items.get(name) ?? []
      targets.push(labels[row.id])
      items.set(name, targets)
    }
  }
  return Array.from(items, ([name, targets]) => ({ name, targets }))
}

export function count(n: number, noun: string) {
  return n + ' ' + noun + (n === 1 ? '' : noun === 'harness' ? 'es' : 's')
}
