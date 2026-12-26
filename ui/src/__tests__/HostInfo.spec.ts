import { beforeEach, describe, expect, it, vi } from 'vitest'
import { a11yViolations } from './a11y'
import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import type { HostInfo } from '../stores/vms'

const hostInfo = vi.fn()
vi.mock('../bindings', () => ({ commands: { hostInfo: () => hostInfo() } }))

import HostView from '../components/HostInfo.vue'

const resources = {
  cpu_count: 10,
  physical_cores: 10,
  memory_mib: 32768,
  library_dir: '/Users/me/Library/Application Support/Jellybean/VMs',
  disk_free_mib: 204800,
}

const found: HostInfo = {
  host_arch: 'aarch64',
  os: 'macos',
  os_description: 'macOS 26.2 (25C56)',
  cpu_model: 'Apple M4',
  qemu_found: true,
  binaries: {
    aarch64: '/opt/homebrew/bin/qemu-system-aarch64',
    x86_64: '/opt/homebrew/bin/qemu-system-x86_64',
    img: '/opt/homebrew/bin/qemu-img',
  },
  version: { major: 9, minor: 2, patch: 0 },
  min_version: { major: 8, minor: 2, patch: 0 },
  version_supported: true,
  guests: [
    {
      arch: 'aarch64',
      binary: '/opt/homebrew/bin/qemu-system-aarch64',
      version: { major: 9, minor: 2, patch: 0 },
      accelerators: ['tcg', 'hvf'],
      native: true,
      error: null,
    },
    {
      arch: 'x86_64',
      binary: '/opt/homebrew/bin/qemu-system-x86_64',
      version: { major: 9, minor: 2, patch: 0 },
      accelerators: ['tcg', 'hvf'],
      native: false,
      error: null,
    },
  ],
  firmware: {
    share_dir: '/opt/homebrew/share/qemu',
    files: [
      {
        arch: 'aarch64',
        role: 'code',
        file_name: 'edk2-aarch64-code.fd',
        path: '/opt/homebrew/share/qemu/edk2-aarch64-code.fd',
        optional: false,
      },
    ],
  },
  resources,
  warnings: [],
  install_hint: null,
  vmnet: { shared: [], bridged: [], bridge_helper: null },
  swtpm: '/opt/homebrew/bin/swtpm',
  kvm: null,
  linux_family: null,
  flatpak: false,
}

const missing: HostInfo = {
  ...found,
  qemu_found: false,
  binaries: { aarch64: null, x86_64: null, img: null },
  version: null,
  version_supported: false,
  guests: found.guests.map((g) => ({
    ...g,
    binary: null,
    version: null,
    accelerators: [],
    native: false,
  })),
  firmware: { share_dir: null, files: [] },
  warnings: ['QEMU was not found.'],
  install_hint: 'brew install qemu',
}

describe('HostInfo', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    hostInfo.mockReset()
  })

  it('shows version, accelerators and native/emulated per arch', async () => {
    hostInfo.mockResolvedValue(found)
    const wrapper = mount(HostView)
    await flushPromises()
    expect(wrapper.text()).toContain('QEMU 9.2.0')
    expect(wrapper.find('[data-test="guest-aarch64"] .badge').text()).toBe('Native')
    expect(wrapper.find('[data-test="guest-x86_64"] .badge').text()).toBe('Emulated')
    expect(wrapper.find('[data-test="guest-aarch64"]').text()).toContain('hvf')
    expect(wrapper.text()).toContain('edk2-aarch64-code.fd')
    expect(wrapper.find('[data-test="install-hint"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="tools"]').text()).toContain('/opt/homebrew/bin/swtpm')
  })

  it('names the OS and CPU model', async () => {
    hostInfo.mockResolvedValue({
      ...found,
      os: 'linux',
      os_description: 'Ubuntu 26.04.1 LTS',
      cpu_model: 'Intel Core i7',
    })
    const wrapper = mount(HostView)
    await flushPromises()
    const os = wrapper.get('[data-test="host-os"]').text()
    expect(os).toContain('Ubuntu 26.04.1 LTS')
    expect(os).toContain('(Intel Core i7)')
  })

  it('tells how to install swtpm when it is missing', async () => {
    hostInfo.mockResolvedValue({ ...found, swtpm: null })
    const wrapper = mount(HostView)
    await flushPromises()
    expect(wrapper.find('[data-test="tools"]').text()).toContain('brew install swtpm')
  })

  it('gives the distribution’s swtpm command on Linux, none for an unknown one', async () => {
    hostInfo.mockResolvedValue({ ...found, os: 'linux', linux_family: 'fedora', swtpm: null })
    let wrapper = mount(HostView)
    await flushPromises()
    expect(wrapper.get('[data-test="swtpm-missing"]').text()).toContain('sudo dnf install swtpm')
    setActivePinia(createPinia()) // the store loads the host once
    hostInfo.mockResolvedValue({ ...found, os: 'linux', linux_family: null, swtpm: null })
    wrapper = mount(HostView)
    await flushPromises()
    expect(wrapper.get('[data-test="swtpm-missing"]').text()).not.toContain('Install with')
  })

  it('shows the install command with a Copy button when QEMU is missing', async () => {
    hostInfo.mockResolvedValue(missing)
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true })

    const wrapper = mount(HostView)
    await flushPromises()
    const hint = wrapper.find('[data-test="install-hint"]')
    expect(hint.text()).toContain('QEMU is not installed')
    expect(hint.text()).toContain('brew install qemu')
    await wrapper.find('[data-test="copy-install"]').trigger('click')
    await flushPromises()
    expect(writeText).toHaveBeenCalledWith('brew install qemu')
    expect(wrapper.find('[data-test="copy-install"]').text()).toBe('Copied')
  })

  it('runs detection again on Check again', async () => {
    hostInfo.mockResolvedValueOnce(missing).mockResolvedValueOnce(found)
    const wrapper = mount(HostView)
    await flushPromises()
    expect(wrapper.find('[data-test="install-hint"]').exists()).toBe(true)
    await wrapper.find('[data-test="host-refresh"]').trigger('click')
    await flushPromises()
    expect(hostInfo).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-test="install-hint"]').exists()).toBe(false)
  })

  it('shows backend errors', async () => {
    hostInfo.mockRejectedValue({ kind: 'Qemu', message: 'boom' })
    const wrapper = mount(HostView)
    await flushPromises()
    expect(wrapper.find('[role="alert"]').text()).toContain('boom')
  })
})

const foundHost = found

describe('HostInfo accessibility', () => {
  it('has no axe violations with QEMU found or missing', async () => {
    setActivePinia(createPinia())
    const found: string[] = []
    for (const [name, info] of [
      ['found', foundHost],
      ['missing', missing],
    ] as const) {
      hostInfo.mockReset().mockResolvedValue(info)
      const w = mount(HostView, { attachTo: document.body })
      await flushPromises()
      for (const v of await a11yViolations(w.element)) found.push(`${name}: ${v}`)
      w.unmount()
    }
    expect(found).toEqual([])
  })
})
