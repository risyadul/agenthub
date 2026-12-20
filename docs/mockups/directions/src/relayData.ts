import { Archive, Compass, FileSearch, FolderGit2, Network } from 'lucide-react'
import { inventory, isServer, type Item, type Change } from './data'

export const discoveries: Item[] = [
  { name: 'pine-repo', kind: 'STDIO', targets: [0, 1], icon: FolderGit2, secretKey: 'PINE_TOKEN' },
  { name: 'quartz-search', kind: 'HTTP', targets: [1, 2], icon: FileSearch },
  { name: 'mesh-inspector', kind: 'STDIO', targets: [0, 2], icon: Network },
  { name: 'plan-release', kind: 'Automatic', targets: [0, 1, 2], icon: Compass },
  { name: 'archive-notes', kind: 'Automatic', targets: [0, 2], icon: Archive },
]

// Eject uses the last applied snapshot. The native atlas-db on Claude is unmanaged.
export const initialServers = inventory
  .filter(isServer)
  .map((item) => (item.name === 'atlas-db' ? { ...item, targets: [1, 2] } : item))

export const initialSkills = inventory
  .filter((item) => !isServer(item))
  .map((item) =>
    item.name === 'review-patch' ? { ...item, manualOnly: false, kind: 'Automatic' } : item,
  )

export function policy(item: Item, i: number) {
  if (!item.targets.includes(i)) return 'Excluded'
  return item.manualOnly && i !== 2 ? 'Manual only' : 'Automatic'
}

export function hidden(item: Item, i: number) {
  return item.targets.includes(i) && i !== 1 && !!item.hideFromMenu
}

export function warnings(item: Item) {
  if (item.external)
    return [
      'External skills are linked read-only. Copy this skill into skills/ to change its policies, or exclude harnesses where automatic use is unsafe.',
    ]
  const notes = []
  if (item.manualOnly && item.targets.includes(2))
    notes.push(
      'Antigravity always allows automatic use of enabled skills. Exclude Antigravity if auto-trigger is unsafe.',
    )
  if (item.hideFromMenu && item.targets.includes(1))
    notes.push('Codex still lists enabled skills in the slash menu.')
  return notes
}

export function updatePolicy(
  item: Item,
  edit: Pick<Partial<Item>, 'manualOnly' | 'hideFromMenu' | 'targets'>,
) {
  const next = { ...item, ...edit }
  const modes = new Set(next.targets.map((i) => policy(next, i)))
  next.kind = modes.size > 1 ? 'Mixed' : (modes.values().next().value ?? 'Excluded')
  return next
}

export function skillChanges(items: Item[], baseline: Item[]): Change[] {
  return items
    .filter((item) => !isServer(item))
    .flatMap((item) => {
      const before = baseline.find((x) => x.name === item.name)
      const targets = [0, 1, 2].filter((i) =>
        before
          ? policy(item, i) !== policy(before, i) || hidden(item, i) !== hidden(before, i)
          : item.targets.includes(i),
      )
      return targets.length
        ? [{ name: item.name, targets, action: before ? 'Update policy' : 'Adopt skill' }]
        : []
    })
}

export const restart = [
  'Restart the Claude session or reconnect via /mcp.',
  'Restart the Codex CLI or desktop session.',
  'Choose Restart in the Antigravity /mcp panel.',
]
