import { defineStore } from 'pinia'
import { call, toApiError } from '../api'
import {
  commands,
  type HostInterface_Serialize,
  type NetworkConfig_Serialize,
  type SharedNetworkSpec,
  type VmnetDesired,
  type VmnetInfo,
  type VmnetServiceStatus_Serialize,
} from '../bindings'
import { DEFAULT_SHARED, nextShared, sameShared, subnetText } from '../sharedNetworks'
import { useVmsStore } from './vms'
import { hostName } from '../platform'

/** A network a VM's card needs: `shared:<name>` or a bridged interface (`en0`). */
export interface NetworkNeed {
  key: string
  title: string
}

/** `shared:lab`: the key of a shared network. */
export function sharedKey(name: string): string {
  return `shared:${name}`
}

/** `Shared network` for `default`, else `Shared network lab`. */
export function sharedTitle(name: string): string {
  return name === DEFAULT_SHARED ? 'Shared network' : `Shared network ${name}`
}

/** The network a card needs, or null for a NAT card. */
export function needOf(net: NetworkConfig_Serialize): NetworkNeed | null {
  if (net.mode === 'vmnet_shared') {
    const name = net.shared_network || DEFAULT_SHARED
    return { key: sharedKey(name), title: sharedTitle(name) }
  }
  if (net.mode === 'vmnet_bridged') {
    const iface = net.bridge_interface || 'en0'
    return { key: iface, title: `Bridged to ${iface}` }
  }
  return null
}

/** The networks `nets` need that have no socket in `info`, without repeats. */
export function missingNetworks(nets: NetworkConfig_Serialize[], info: VmnetInfo): NetworkNeed[] {
  const out: NetworkNeed[] = []
  for (const net of nets) {
    const need = needOf(net)
    if (!need || out.some((n) => n.key === need.key)) continue
    const ready = need.key.startsWith('shared:')
      ? info.shared.some((s) => sharedKey(s.name) === need.key)
      : info.bridged.some((b) => b.interface === need.key)
    if (!ready) out.push(need)
  }
  return out
}

/** Settles the open "set up networks" request (see `ensureFor`). */
let settleSetup: ((go: boolean) => void) | null = null

export type VmnetStatus = VmnetServiceStatus_Serialize

/** One bridged row of Preferences → Network. */
export interface NetworkRow {
  /** The interface, e.g. `en0`. */
  key: string
  title: string
  detail: string
  /** A daemon for it is installed. */
  installed: boolean
  /** Its daemon answers. */
  running: boolean
  /** It can be switched on (an interface vmnet can bridge to now, or one already on). */
  available: boolean
}

/** What is installed now, as a wish (`VmnetServiceStatus::desired` in jellybean-core). */
export function installedDesired(status: VmnetStatus): VmnetDesired {
  return {
    shared: status.daemons.flatMap((d) => (d.shared ? [{ ...d.shared }] : [])),
    bridged: status.daemons.flatMap((d) => (d.interface ? [d.interface] : [])).sort(),
  }
}

export function sameDesired(a: VmnetDesired, b: VmnetDesired): boolean {
  return (
    sameShared(a.shared, b.shared) && [...a.bridged].sort().join() === [...b.bridged].sort().join()
  )
}

/** A copy that can be edited without touching `d`. */
export function copyDesired(d: VmnetDesired): VmnetDesired {
  return { shared: d.shared.map((s) => ({ ...s })), bridged: [...d.bridged] }
}

/** The installed shared network called `name`, with whether its daemon answers. */
export function sharedDaemon(status: VmnetStatus | null, name: string) {
  return status?.daemons.find((d) => d.shared?.name === name) ?? null
}

/** `192.168.107.0/24, DHCP up to .254`. */
export function sharedDetail(spec: SharedNetworkSpec): string {
  const subnet = subnetText(spec)
  return subnet ? `${subnet}, DHCP up to ${spec.dhcp_end}` : ''
}

function capitalise(s: string): string {
  return s.charAt(0).toUpperCase() + s.slice(1)
}

function interfaceTitle(i: HostInterface_Serialize): string {
  // Some port names carry the device already: "Ethernet Adapter (en3)".
  return i.name.includes(i.device) ? i.name : `${i.name} (${i.device})`
}

/** The bridged rows to show: every interface offered or already bridged. */
export function networkRows(status: VmnetStatus, mac: boolean = !status.linux): NetworkRow[] {
  const daemon = (iface: string) => status.daemons.find((d) => d.interface === iface)
  // Linux bridges a port through NetworkManager or systemd-networkd; without one, none can be.
  const noStack = !!status.linux && !status.linux.stack
  const rows: NetworkRow[] = []
  for (const i of status.interfaces) {
    const d = daemon(i.device)
    const can = i.bridgeable && !noStack
    rows.push({
      key: i.device,
      title: `Bridged to ${interfaceTitle(i)}`,
      detail: can
        ? i.ipv4
          ? `The guest joins the network ${hostName(mac)} is on (${i.ipv4}).`
          : 'The guest joins this network.'
        : i.bridgeable
          ? 'Needs NetworkManager or systemd-networkd to manage this port.'
          : `${capitalise(i.note ?? 'not connected')}.`,
      installed: !!d,
      running: !!d?.running,
      available: can || !!d,
    })
  }
  // A bridged network whose interface is gone (unplugged adapter): still listed, to turn off.
  for (const d of status.daemons) {
    if (d.interface && !status.interfaces.some((i) => i.device === d.interface))
      rows.push({
        key: d.interface,
        title: `Bridged to ${d.interface}`,
        detail: `This interface is not on ${hostName(mac)} right now.`,
        installed: true,
        running: d.running,
        available: true,
      })
  }
  return rows
}

/**
 * Preferences → Network: Jellybean's vmnet daemons (Shared and Bridged networks). Changes go
 * through `vmnet_apply`, which shows macOS's administrator password dialog once.
 */
export const useNetworkStore = defineStore('network', {
  state: () => ({
    status: null as VmnetStatus | null,
    loading: false,
    /** What runs now: '' (nothing), 'apply' (password dialog / daemons starting), 'install'. */
    busy: '' as '' | 'apply' | 'install',
    error: null as string | null,
    /** A short note about the last change, e.g. that it was cancelled. */
    notice: null as string | null,
    /** The open "set up networks before starting" dialog, if any. */
    setup: null as { vmName: string; needs: NetworkNeed[] } | null,
  }),
  getters: {
    installed: (state): VmnetDesired =>
      state.status ? installedDesired(state.status) : { shared: [], bridged: [] },
    /** Names of the installed shared networks. */
    sharedNames: (state): string[] =>
      state.status?.daemons.flatMap((d) => (d.shared ? [d.shared.name] : [])) ?? [],
    /**
     * Networks can be changed: macOS has socket_vmnet in Homebrew or installed; Linux has
     * pkexec for the password prompt.
     */
    binaryReady: (state): boolean => {
      const s = state.status
      if (!s) return false
      if (s.linux) return !!s.linux.pkexec
      return !!s.homebrew_binary || !!s.installed_version
    },
    /** Linux: shared networks also need dnsmasq. */
    sharedReady(state): boolean {
      return this.binaryReady && (!state.status?.linux || !!state.status.linux.dnsmasq)
    },
    rows: (state): NetworkRow[] => (state.status ? networkRows(state.status) : []),
  },
  actions: {
    async load() {
      this.loading = true
      try {
        this.status = await call(commands.vmnetStatus)
        this.error = null
      } catch (e) {
        this.error = toApiError(e).message
      } finally {
        this.loading = false
      }
    },
    /**
     * Makes the installed networks match `desired` (one password dialog). Resolves to true when
     * it changed something. VM settings see the new networks at once (host info is reloaded).
     */
    async apply(desired: VmnetDesired): Promise<boolean> {
      if (this.busy) return false
      this.busy = 'apply'
      this.error = null
      this.notice = null
      try {
        const res = await call(commands.vmnetApply, desired)
        this.status = res.status
        if (res.cancelled) {
          this.notice = 'Cancelled: nothing was changed.'
          return false
        }
        const down = res.status.daemons.filter((d) => !d.running)
        if (down.length)
          this.error = `Set up, but not answering yet: ${down.map((d) => d.label).join(', ')}. Check again in a moment.`
        void useVmsStore().loadHost()
        return true
      } catch (e) {
        this.error = toApiError(e).message
        return false
      } finally {
        this.busy = ''
      }
    },
    /**
     * Turns networks on (`shared:<name>` or interfaces), keeping the others: installs
     * socket_vmnet with Homebrew first if needed, then one password dialog. True when they are
     * set up. Only `default` can be made here; other shared networks come from Preferences.
     */
    async enable(keys: string[]): Promise<boolean> {
      await this.load()
      if (!this.status) return false
      const linux = this.status.linux
      if (linux) {
        const hint = linux.install_hint ? ` Install it with: ${linux.install_hint}` : ''
        if (!linux.pkexec) {
          this.error = `pkexec is needed to ask for your password.${hint}`
          return false
        }
        if (keys.some((k) => k.startsWith('shared:')) && !linux.dnsmasq) {
          this.error = `dnsmasq is needed for Shared networks.${hint}`
          return false
        }
      } else if (!this.binaryReady) {
        if (!this.status.brew) {
          this.error =
            'socket_vmnet is needed and comes from Homebrew. Install Homebrew (brew.sh) first.'
          return false
        }
        await this.installBinary()
        if (!this.binaryReady) return false
      }
      const want = copyDesired(this.installed)
      for (const key of keys) {
        if (key.startsWith('shared:')) {
          const name = key.slice('shared:'.length)
          if (want.shared.some((s) => s.name === name)) continue
          if (name !== DEFAULT_SHARED) {
            this.error = `There is no shared network called "${name}". Create it in Preferences → Network, or pick another one for the card.`
            return false
          }
          want.shared.push(nextShared(want.shared))
        } else if (!want.bridged.includes(key)) want.bridged.push(key)
      }
      if (sameDesired(want, this.installed)) return true
      return this.apply(want)
    },
    /**
     * Before starting a VM: when a Shared or Bridged card's network isn't set up, asks (dialog)
     * whether to set it up now. Resolves to true when the VM can start.
     */
    async ensureFor(vmName: string, nets: NetworkConfig_Serialize[]): Promise<boolean> {
      if (!nets.some((n) => needOf(n))) return true
      let missing: NetworkNeed[]
      try {
        missing = missingNetworks(nets, await call(commands.vmnetSockets))
      } catch {
        return true // The start reports the problem itself.
      }
      if (!missing.length) return true
      // Whether socket_vmnet must be installed first shows in the dialog.
      await this.load()
      // Nothing can be set up here (the Flatpak): the start explains why the card can't run.
      if (this.status && !this.status.supported) return true
      this.error = null
      this.notice = null
      settleSetup?.(false)
      this.setup = { vmName, needs: missing }
      const go = await new Promise<boolean>((resolve) => (settleSetup = resolve))
      return go
    },
    /** The dialog's "Set up and start": sets the networks up, then lets the start go on. */
    async confirmSetup() {
      if (!this.setup) return
      const ok = await this.enable(this.setup.needs.map((n) => n.key))
      if (!ok) return // Stays open with the error or the "cancelled" note.
      this.setup = null
      settleSetup?.(true)
      settleSetup = null
    },
    cancelSetup() {
      this.setup = null
      settleSetup?.(false)
      settleSetup = null
    },
    async removeAll(): Promise<boolean> {
      return this.apply({ shared: [], bridged: [] })
    },
    async installBinary() {
      if (this.busy) return
      this.busy = 'install'
      this.error = null
      try {
        this.status = await call(commands.vmnetInstallBinary)
      } catch (e) {
        this.error = toApiError(e).message
      } finally {
        this.busy = ''
      }
    },
  },
})
