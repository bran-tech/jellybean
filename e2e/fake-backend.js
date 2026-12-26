// A fake Tauri backend for the end-to-end tests: an in-memory VM library behind the same
// IPC the Rust side offers (modelled on @tauri-apps/api/mocks). Loaded into the page before
// the app starts; `window.__E2E__` lets tests look inside. Plain JS: it runs as an init
// script, not through Vite.
;(() => {
  const fixtures = window.__E2E_FIXTURES__
  const LIB = '/Users/me/Library/Application Support/Jellybean/VMs'
  const state = {
    vms: [],
    calls: [],
    unknown: [],
    deleted: [],
    /** Fixed answers by command name, set by tests (here or in `window.__E2E_OVERRIDES__`). */
    overrides: {},
    prefs: {
      qemu_dir: null,
      library_dir: null,
      default_cores: null,
      default_memory_mib: null,
      theme: 'light',
      on_quit: 'ask',
      shutdown_timeout_secs: 60,
      keep_logs: 5,
      external_vms: [],
    },
  }
  window.__E2E__ = state

  const clone = (v) => JSON.parse(JSON.stringify(v))
  const entryOf = (config) => ({
    path: `${LIB}/${config.name}.jellybean`,
    folder_name: config.name,
    config: clone(config),
    error: null,
    last_used: null,
    external: false,
  })
  const find = (id) => {
    const e = state.vms.find((v) => v.config && v.config.id === id)
    if (!e) throw { kind: 'NotFound', message: `No VM with id ${id}.` }
    return e
  }
  const replace = (id, entry) => {
    state.vms = state.vms.map((v) => (v.config && v.config.id === id ? entry : v))
    return clone(entry)
  }

  const commands = {
    app_version: () => '0.0.0-e2e',
    host_info: () => clone(fixtures.host),
    vmnet_status: () => ({
      supported: true,
      daemons: [
        {
          label: 'dev.jellybean.vmnet.shared.default',
          interface: null,
          shared: {
            name: 'default',
            gateway: '192.168.107.1',
            mask: '255.255.255.0',
            dhcp_end: '192.168.107.254',
          },
          socket: '/var/run/dev.jellybean.vmnet.shared.default',
          bridge: null,
          running: true,
        },
      ],
      installed_version: '1.2.2',
      homebrew_binary: '/opt/homebrew/Cellar/socket_vmnet/1.2.2/bin/socket_vmnet',
      homebrew_version: '1.2.2',
      brew: '/opt/homebrew/bin/brew',
      linux: null,
      interfaces: [
        { device: 'en0', name: 'Wi-Fi', ipv4: '192.168.1.20', bridgeable: true, note: null },
        { device: 'en3', name: 'Ethernet', ipv4: null, bridgeable: false, note: 'not connected' },
      ],
    }),
    get_preferences: () => clone(state.prefs),
    set_preferences: ({ prefs }) => (state.prefs = { ...state.prefs, ...prefs }),
    default_library_dir: () => LIB,
    list_vms: () => clone(state.vms),
    get_vm_states: () =>
      state.vms
        .filter((v) => v.config)
        .map((v) => ({ id: v.config.id, state: { state: 'stopped' }, accel: null })),
    vm_thumbnails: () => [],
    vm_drives: () => [],
    vm_preset: ({ arch, os }) => {
      const config = clone(fixtures.presets[`${arch}-${os}`])
      config.id = crypto.randomUUID()
      return { config, disk_gib: os === 'windows' ? 64 : 32 }
    },
    create_vm_from: ({ config }) => {
      if (state.vms.some((v) => v.folder_name === config.name)) {
        throw { kind: 'AlreadyExists', message: `A VM named "${config.name}" already exists.` }
      }
      const entry = entryOf({ ...config, id: config.id || crypto.randomUUID() })
      state.vms.push(entry)
      return clone(entry)
    },
    update_vm: ({ config }) => {
      const old = find(config.id)
      return replace(config.id, { ...old, config: clone(config) })
    },
    rename_vm: ({ id, name }) => {
      const old = find(id)
      return replace(id, entryOf({ ...old.config, name }))
    },
    delete_vm: ({ id }) => {
      find(id)
      state.deleted.push(id)
      state.vms = state.vms.filter((v) => !(v.config && v.config.id === id))
      return null
    },
    vm_logs: () => [],
    set_vm_menu: () => null,
    snapshot_eligibility: () => ({
      allowed: true,
      reasons: [],
      warnings: [],
      drives: ['disk0'],
      vmstate: 'disk0',
    }),
    list_snapshots: () => [],
    'plugin:dialog|open': () => '/Users/me/Downloads/alpine-virt-aarch64.iso',
  }

  // Events (the frontend's listen/emit), as mockIPC does with shouldMockEvents.
  const callbacks = new Map()
  const listeners = new Map()
  const transformCallback = (cb, once = false) => {
    const id = crypto.getRandomValues(new Uint32Array(1))[0]
    callbacks.set(id, (data) => {
      if (once) callbacks.delete(id)
      return cb && cb(data)
    })
    return id
  }
  const events = {
    'plugin:event|listen': ({ event, handler }) => {
      if (!listeners.has(event)) listeners.set(event, [])
      listeners.get(event).push(handler)
      return handler
    },
    'plugin:event|unlisten': ({ event, eventId }) => {
      const list = listeners.get(event) || []
      const i = list.indexOf(eventId)
      if (i >= 0) list.splice(i, 1)
      return null
    },
    'plugin:event|emit': ({ event, payload }) => {
      for (const h of [...(listeners.get(event) || [])]) {
        const cb = callbacks.get(h)
        if (cb) cb({ event, payload, id: h })
      }
      return null
    },
  }
  events['plugin:event|emit_to'] = events['plugin:event|emit']

  window.__TAURI_INTERNALS__ = {
    metadata: {
      currentWindow: { label: 'main' },
      currentWebview: { windowLabel: 'main', label: 'main' },
    },
    transformCallback,
    unregisterCallback: (id) => callbacks.delete(id),
    runCallback: (id, data) => callbacks.get(id) && callbacks.get(id)(data),
    callbacks,
    convertFileSrc: (p) => p,
    invoke: async (cmd, args = {}) => {
      state.calls.push({ cmd, args: clone(args ?? {}) })
      // Set before the app starts (an init script) or later from a test.
      const overrides = { ...(window.__E2E_OVERRIDES__ || {}), ...state.overrides }
      if (cmd in overrides) return clone(overrides[cmd])
      const handler = commands[cmd] || events[cmd]
      if (handler) return handler(args)
      // Window and other plugin calls (focus, title, …) do nothing here.
      if (!cmd.startsWith('plugin:')) state.unknown.push(cmd)
      return null
    },
  }
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} }
})()
