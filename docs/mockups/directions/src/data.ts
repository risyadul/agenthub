import {
  Boxes,
  Braces,
  Cylinder,
  FileCode2,
  GitPullRequest,
  Layers,
  Library,
  ListChecks,
  Map,
  Orbit,
  ScanLine,
  SquareTerminal,
} from 'lucide-react'

export const harnesses = ['Claude Code', 'Codex', 'Antigravity']
export const versions = ['2.1.42', '0.178.0', '1.5.32']
export const servers = 'MCP servers'
export const skills = 'Skills'
export const pending = 'Pending changes'
export const overview = 'Overview'

export type Item = {
  name: string
  kind: string
  targets: number[]
  icon: typeof Cylinder
  manualOnly?: boolean
  hideFromMenu?: boolean
  external?: boolean
  secretKey?: string
  endpoint?: string
  command?: string
  args?: string[]
  source?: string
  alias?: string
}

export const inventory: Item[] = [
  { name: 'atlas-db', secretKey: 'ATLAS_TOKEN', kind: 'STDIO', targets: [0, 1, 2], icon: Cylinder },
  { name: 'orbit-issues', secretKey: 'Authorization', kind: 'HTTP', targets: [0, 1], icon: Orbit },
  { name: 'lumen-docs', kind: 'HTTP', targets: [0, 1, 2], icon: Library },
  { name: 'pixel-kit', kind: 'STDIO', targets: [0, 2], icon: Boxes },
  { name: 'route-maps', kind: 'HTTP', targets: [1, 2], icon: Map },
  { name: 'shell-lab', kind: 'STDIO', targets: [0, 1], icon: SquareTerminal },
  {
    name: 'review-patch',
    manualOnly: true,
    kind: 'Manual only',
    targets: [0, 1],
    icon: GitPullRequest,
  },
  { name: 'trace-errors', kind: 'Automatic', targets: [0, 1, 2], icon: ScanLine },
  { name: 'write-tests', kind: 'Automatic', targets: [0, 1, 2], icon: ListChecks },
  { name: 'audit-schema', manualOnly: true, kind: 'Manual only', targets: [1], icon: Braces },
  { name: 'draft-notes', kind: 'Automatic', targets: [0, 2], icon: FileCode2 },
  { name: 'inspect-layers', external: true, kind: 'Automatic', targets: [0, 2], icon: Layers },
]

export const isServer = (item: Item) => ['HTTP', 'STDIO'].includes(item.kind)
export const changeList = [
  { name: 'atlas-db', action: 'Add server', targets: [0] },
  { name: 'review-patch', action: 'Set manual only', targets: [1] },
  {
    name: 'orbit-issues',
    action: 'Move Authorization header to local 0600 store',
    targets: [0, 1],
  },
]
export type Change = (typeof changeList)[number]
export const recipients = (change: Change) => change.targets.map((i) => harnesses[i]).join(', ')
