// The keyboard shortcuts, as listed by Help → Keyboard Shortcuts. The menu bar
// (src-tauri/src/menu.rs) and the in-page handlers implement them.

export interface Shortcut {
  /** As on a Mac; see `keyLabel` for other platforms. */
  keys: string
  action: string
  /** The keys off macOS when they are not just the Mac ones spelled out. */
  otherKeys?: string
}

export const SHORTCUT_GROUPS: { title: string; items: Shortcut[] }[] = [
  {
    title: 'App',
    items: [
      { keys: '⌘K', action: 'Command palette' },
      { keys: '⌘N', action: 'New VM' },
      { keys: '⌘O', action: 'Import an exported VM' },
      { keys: '⇧⌘O', action: 'Add an existing VM folder' },
      { keys: '⌘,', action: 'Preferences' },
      { keys: '⌃⌘S', action: 'Show or hide the sidebar', otherKeys: 'Ctrl+B' },
      { keys: '⌘/', action: 'This list' },
      { keys: '⌘W', action: 'Close the window' },
      { keys: '⌘Q', action: 'Quit' },
    ],
  },
  {
    title: 'Selected VM (or the console window’s VM)',
    items: [
      { keys: '⌘R', action: 'Start' },
      { keys: '⇧⌘R', action: 'Shut down' },
      { keys: '⌥⌘P', action: 'Pause' },
      { keys: '⌥⌘R', action: 'Resume' },
      { keys: '⇧⌘E', action: 'Open the console' },
      { keys: '⌘I', action: 'Settings' },
    ],
  },
  {
    title: 'VM list',
    items: [
      { keys: '↑ ↓', action: 'Select the previous or next VM' },
      { keys: '↩', action: 'Start the selected VM' },
      { keys: '⌫', action: 'Move the selected VM to the Trash' },
    ],
  },
  {
    title: 'Console window',
    items: [
      { keys: '⌃⌥', action: 'Release the mouse and keyboard' },
      { keys: '⌃⌘F', action: 'Full screen', otherKeys: 'F11' },
    ],
  },
]
