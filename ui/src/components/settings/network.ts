import type {
  Arch,
  HostInterface_Serialize,
  NetworkConfig_Serialize,
  NetworkMode,
  OsKind,
  VmnetInfo,
} from '../../bindings'
import { DEFAULT_SHARED } from '../../sharedNetworks'
import { sharedKey, sharedTitle } from '../../stores/network'
import type { Option } from './options'
import { hostName, isMac, thisHost } from '../../platform'

/** Why Shared and Bridged cards can't run in the Flatpak (no host bridges from the sandbox). */
export const VMNET_UNSUPPORTED =
  "Shared and Bridged networks can't be set up from the Flatpak. NAT with port forwards works."

/** The most network cards a VM can have (`MAX_NETWORKS` in jellybean-core). */
export const MAX_NETWORKS = 8

/** Every network mode with its label, as the settings and the VM page show it. */
export const NETWORK_LABELS: Record<NetworkMode, string> = {
  user: 'NAT',
  vmnet_shared: 'Shared (vmnet)',
  vmnet_bridged: 'Bridged',
}

/** A mode's label on this platform: Shared is vmnet's on macOS, a host bridge on Linux. */
export function networkLabel(mode: NetworkMode, mac: boolean = isMac()): string {
  return !mac && mode === 'vmnet_shared' ? 'Shared' : NETWORK_LABELS[mode]
}

/** The card model a new card gets (`default_nic_model` in jellybean-core). */
export function defaultNicModel(arch: Arch, os: OsKind): string {
  return arch === 'x86_64' && os !== 'linux' ? 'e1000e' : 'virtio-net-pci'
}

/** One card in a line, as the VM page lists it: `Bridged (en0)`, `NAT`. */
export function cardLabel(net: NetworkConfig_Serialize): string {
  const label = networkLabel(net.mode)
  if (net.mode === 'vmnet_bridged' && net.bridge_interface)
    return `${label} (${net.bridge_interface})`
  if (net.mode === 'vmnet_shared' && net.shared_network && net.shared_network !== DEFAULT_SHARED)
    return `Shared (${net.shared_network})`
  return label
}

export function isVmnet(mode: NetworkMode): boolean {
  return mode === 'vmnet_shared' || mode === 'vmnet_bridged'
}

/**
 * The modes to offer, in menu order. Where Shared and Bridged can't be set up (`supported`
 * false: the Flatpak) only NAT, plus the card's `current` mode, marked as such.
 */
export function networkOptions(
  supported: boolean = true,
  current?: NetworkMode,
  mac: boolean = isMac(),
): Option[] {
  const modes: NetworkMode[] = supported ? ['user', 'vmnet_shared', 'vmnet_bridged'] : ['user']
  const out = modes.map((value) => ({ value, label: networkLabel(value, mac) }))
  if (current && !modes.includes(current))
    out.push({ value: current, label: `${networkLabel(current, mac)} — not available here` })
  return out
}

/** What the guest gets in each mode (the hint under the select). */
export function networkHint(
  mode: NetworkMode,
  supported: boolean = true,
  mac: boolean = isMac(),
): string {
  if (!supported && isVmnet(mode)) return VMNET_UNSUPPORTED
  const host = hostName(mac)
  switch (mode) {
    case 'user':
      return `The guest reaches the internet through ${host}. Use port forwards to reach it.`
    case 'vmnet_shared':
      return `The guest gets its own address on a private network ${host} can reach (set up in Preferences → Network).`
    case 'vmnet_bridged':
      return mac
        ? 'The guest joins your Mac’s network like another computer and gets an address from your router.'
        : 'The guest joins this computer’s wired network like another computer and gets an address from your router.'
  }
}

/** Whether the network a Shared or Bridged card needs is set up on this host. */
export interface VmnetStatus {
  ready: boolean
  /** The socket in use, or Jellybean's own where it will be (macOS); the bridge (Linux). */
  socket: string
  /** `shared` or the interface: what Preferences → Network turns on. */
  key: string
  /** `Shared network` / `Bridged to en0`, as Preferences → Network names it. */
  name: string
}

/** null for NAT cards. */
export function vmnetStatus(
  net: NetworkConfig_Serialize,
  info: VmnetInfo | null,
  mac: boolean = isMac(),
): VmnetStatus | null {
  if (net.mode === 'vmnet_shared') {
    const name = net.shared_network || DEFAULT_SHARED
    const found = info?.shared.find((s) => s.name === name)
    return {
      ready: !!found,
      socket: mac ? (found?.socket ?? `/var/run/dev.jellybean.vmnet.shared.${name}`) : `jb-${name}`,
      key: sharedKey(name),
      name: sharedTitle(name),
    }
  }
  if (net.mode === 'vmnet_bridged') {
    const iface = net.bridge_interface || 'en0'
    const found = info?.bridged.find((b) => b.interface === iface)
    return {
      ready: !!found,
      socket: mac
        ? (found?.socket ?? `/var/run/dev.jellybean.vmnet.bridged.${iface}`)
        : linuxBridgedBridge(iface),
      key: iface,
      name: `Bridged to ${iface}`,
    }
  }
  return null
}

/** `jbbr-<port>`, the port's last 10 characters (`bridged_bridge` in jellybean-core). */
export function linuxBridgedBridge(port: string): string {
  return `jbbr-${port.slice(-10)}`
}

/** The bridged-interface menu: what vmnet can bridge to, plus the card's current choice. */
export function interfaceOptions(
  interfaces: HostInterface_Serialize[],
  current: string | null,
): Option[] {
  const label = (i: HostInterface_Serialize) => {
    const name = i.name.includes(i.device) ? i.name : `${i.name} (${i.device})`
    return i.bridgeable ? name : `${name} — ${i.note ?? 'not connected'}`
  }
  const out = interfaces.map((i) => ({ value: i.device, label: label(i) }))
  if (current && !out.some((o) => o.value === current))
    out.push({ value: current, label: `${current} — not on ${thisHost(isMac())} now` })
  return out
}

/** The shared-network menu of a Shared card: `default`, the installed ones, and its choice. */
export function sharedOptions(installed: string[], current: string | null): Option[] {
  const names = [DEFAULT_SHARED, ...installed.filter((n) => n !== DEFAULT_SHARED).sort()]
  const cur = current || DEFAULT_SHARED
  const out = names.map((n) => ({
    value: n,
    label: installed.includes(n) || n !== DEFAULT_SHARED ? n : `${n} — not set up yet`,
  }))
  if (!names.includes(cur))
    out.push({ value: cur, label: `${cur} — not set up on ${thisHost(isMac())}` })
  return out
}
