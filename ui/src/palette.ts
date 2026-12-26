// The ⌘K command palette: what it offers and how it matches what you type.
import { keyLabel } from './platform'
import type { DotState } from './components/ui/MStatusDot.vue'
import { isStoppedState } from './vmState'

/** One entry of the palette. */
export interface PaletteCommand {
  id: string
  /** What is shown and searched, e.g. "Start Debian". */
  label: string
  /** Shown on the right in a muted colour (a shortcut or what kind of item it is). */
  hint?: string
  /** Section heading. */
  group: 'VMs' | 'Actions' | 'App'
  /** Extra words that match too (not shown). */
  keywords?: string
  run: () => void | Promise<void>
}

/** A VM as the palette needs it. */
export interface PaletteVm {
  id: string
  name: string
  state: DotState
}

/** What the commands do; the app provides these. */
export interface PaletteActions {
  openVm: (id: string) => void
  start: (id: string, name: string) => void
  stop: (id: string, name: string) => void
  console: (id: string) => void
  settings: (id: string) => void
  newVm: () => void
  importArchive: () => void
  addExisting: () => void
  preferences: () => void
  aboutHost: () => void
}

/** Every command for these VMs: each VM's page, then the actions its state allows. */
export function paletteCommands(vms: PaletteVm[], act: PaletteActions): PaletteCommand[] {
  const out: PaletteCommand[] = []
  for (const vm of vms) {
    out.push({
      id: `open:${vm.id}`,
      label: vm.name,
      hint: 'Virtual machine',
      group: 'VMs',
      keywords: 'go show page',
      run: () => act.openVm(vm.id),
    })
  }
  for (const vm of vms) {
    const stopped = isStoppedState(vm.state)
    const live = vm.state === 'running' || vm.state === 'paused'
    if (stopped) {
      out.push({
        id: `start:${vm.id}`,
        label: `Start ${vm.name}`,
        group: 'Actions',
        keywords: 'run boot power on',
        run: () => act.start(vm.id, vm.name),
      })
      out.push({
        id: `settings:${vm.id}`,
        label: `Settings of ${vm.name}`,
        group: 'Actions',
        keywords: 'edit configure',
        run: () => act.settings(vm.id),
      })
    }
    if (live) {
      out.push({
        id: `stop:${vm.id}`,
        label: `Shut Down ${vm.name}`,
        group: 'Actions',
        keywords: 'stop power off halt',
        run: () => act.stop(vm.id, vm.name),
      })
    }
    if (!stopped) {
      out.push({
        id: `console:${vm.id}`,
        label: `Open Console of ${vm.name}`,
        group: 'Actions',
        keywords: 'screen display window',
        run: () => act.console(vm.id),
      })
    }
  }
  out.push(
    {
      id: 'new-vm',
      label: 'New VM…',
      hint: keyLabel('⌘N'),
      group: 'App',
      keywords: 'create add machine',
      run: act.newVm,
    },
    {
      id: 'import-archive',
      label: 'Import Exported VM…',
      group: 'App',
      keywords: 'archive tar zst open',
      run: act.importArchive,
    },
    {
      id: 'add-existing',
      label: 'Add Existing VM…',
      group: 'App',
      keywords: 'folder bundle open jellybean',
      run: act.addExisting,
    },
    {
      id: 'preferences',
      label: 'Preferences…',
      hint: keyLabel('⌘,'),
      group: 'App',
      keywords: 'prefs settings options theme library qemu',
      run: act.preferences,
    },
    {
      id: 'about-host',
      label: 'About this Host',
      group: 'App',
      keywords: 'qemu firmware accelerators info',
      run: act.aboutHost,
    },
  )
  return out
}

/**
 * How well `query` matches `text`, or null if it doesn't. Spaces in the query are ignored; each
 * query character must either follow the previous match directly or start a word of `text`
 * ("sdeb" and "start deb" match "Start Debian", "bt" doesn't match "About"). Longer runs and
 * earlier matches score higher; shorter texts win ties.
 */
export function fuzzyScore(query: string, text: string): number | null {
  const q = query.toLowerCase().replace(/\s+/g, '')
  if (!q) return 0
  const t = text.toLowerCase()
  const starts = new Set<number>()
  for (let i = 0; i < t.length; i++) {
    if (i === 0 || /[\s\-_./()]/.test(t[i - 1] ?? '')) starts.add(i)
  }
  const memo = new Map<string, number | null>()
  // Best score for matching q[qi..] with the previous match at `prev`.
  const best = (qi: number, prev: number): number | null => {
    if (qi === q.length) return 0
    const key = `${qi}:${prev}`
    if (memo.has(key)) return memo.get(key)!
    let result: number | null = null
    for (let i = prev + 1; i < t.length; i++) {
      if (t[i] !== q[qi]) continue
      const run = i === prev + 1 && prev >= 0
      if (!run && !starts.has(i)) continue
      const rest = best(qi + 1, i)
      if (rest === null) continue
      const here = (run ? 6 : 3) - i * 0.05 + rest
      if (result === null || here > result) result = here
    }
    memo.set(key, result)
    return result
  }
  const score = best(0, -1)
  return score === null ? null : score - t.length * 0.01
}

/** Whether every word of `query` starts a word of the command's label or keywords. */
function keywordMatch(query: string, c: PaletteCommand): boolean {
  if (!c.keywords) return false
  const words = `${c.label} ${c.keywords}`.toLowerCase().split(/[\s\-_./()]+/)
  return query
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean)
    .every((q) => words.some((w) => w.startsWith(q)))
}

/** The commands matching `query`, best first; all of them (in order) for an empty query. */
export function searchCommands(commands: PaletteCommand[], query: string): PaletteCommand[] {
  if (!query.trim()) return commands
  return commands
    .map((c, i) => {
      const main = fuzzyScore(query, c.label)
      const score = main ?? (keywordMatch(query, c) ? -20 : null)
      return { c, i, score }
    })
    .filter((r): r is { c: PaletteCommand; i: number; score: number } => r.score !== null)
    .sort((a, b) => b.score - a.score || a.i - b.i)
    .map((r) => r.c)
}
