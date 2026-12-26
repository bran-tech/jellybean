import type { MenuItem } from '../ui/MMenu.vue'
import type { DotState } from '../ui/MStatusDot.vue'
import { fileManagerName, keyLabel } from '../../platform'

export type VmAction =
  | 'start'
  | 'stop'
  | 'pause'
  | 'resume'
  | 'console'
  | 'edit'
  | 'clone'
  | 'attachIso'
  | 'importDisk'
  | 'export'
  | 'finder'
  | 'delete'
  | 'forget'

/**
 * The VM context menu for a VM in `state`. Changing a VM's files needs it stopped. A VM added
 * from outside the library (`external`) is removed from Jellybean instead of trashed.
 */
export function vmMenuItems(state: DotState, external = false): MenuItem[] {
  const stopped = state === 'stopped' || state === 'crashed'
  const running = state === 'running'
  const paused = state === 'paused'
  return [
    { id: 'start', label: 'Start', disabled: !stopped, shortcut: '↩' },
    { id: 'stop', label: 'Shut Down', disabled: !(running || paused) },
    paused
      ? { id: 'resume', label: 'Resume' }
      : { id: 'pause', label: 'Pause', disabled: !running },
    { id: 'console', label: 'Open Console', disabled: stopped },
    { id: 'sep1', separator: true },
    { id: 'edit', label: 'Edit Settings…', disabled: !stopped },
    { id: 'clone', label: 'Clone…', disabled: !stopped },
    { id: 'attachIso', label: 'Attach ISO…', disabled: !stopped },
    { id: 'importDisk', label: 'Import Disk…', disabled: !stopped },
    { id: 'export', label: 'Export…', disabled: !stopped },
    { id: 'finder', label: `Show in ${fileManagerName()}` },
    { id: 'sep2', separator: true },
    external
      ? { id: 'forget', label: 'Remove from Jellybean…', danger: true, disabled: !stopped }
      : {
          id: 'delete',
          label: 'Move to Trash…',
          danger: true,
          disabled: !stopped,
          shortcut: keyLabel('⌫'),
        },
  ]
}

/** The menu of an external VM whose folder can't be read (e.g. its disk is unplugged). */
export function brokenExternalMenuItems(): MenuItem[] {
  return [{ id: 'forget', label: 'Remove from Jellybean…', danger: true }]
}
