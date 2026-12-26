<template>
  <div class="tab">
    <section class="prefs__section">
      <h3 class="tab__label net-help">
        Virtual networks
        <MTooltip wide align="start" placement="bottom" :delay="150">
          <button
            type="button"
            class="net-help__icon"
            aria-label="NAT, Shared and Bridged networks explained"
            data-test="vmnet-help"
          >
            <CircleHelp />
          </button>
          <template #content>
            <div class="net-help__text" data-test="vmnet-help-text">
              <p>
                <strong>NAT</strong> — the guest reaches the internet through {{ host }}, but has no
                address anything can connect to (only port forwards). No setup.
              </p>
              <p>
                <strong>Shared</strong> — the guest gets its own address on a private network inside
                {{ host }} (e.g. 192.168.107.x). {{ Host }} is the gateway and hands out the
                addresses. {{ Host }} and other guests on it reach the guest by IP; other devices on
                your LAN don't see it. It doesn't change when {{ host }} changes Wi-Fi or goes
                offline.
              </p>
              <p>
                <strong>Bridged</strong> — the guest joins your real network like another computer:
                it gets an address from your router and every device on the LAN can reach it. It is
                tied to one {{ linux ? 'wired Ethernet port' : 'Mac interface (Wi-Fi, Ethernet)' }};
                some company or guest networks don't allow the extra device.
                <template v-if="linux">Wi-Fi can't be bridged on Linux.</template>
              </p>
              <p>
                <strong>Which one?</strong> NAT for internet only; Shared to SSH or browse to the
                guest from {{ host }} without exposing it; Bridged when other devices must reach it.
                A VM can combine them with several network cards.
              </p>
            </div>
          </template>
        </MTooltip>
      </h3>
      <span v-if="linux" class="tab__hint">
        NAT works without setup. Shared and Bridged networks are host bridges that Jellybean sets up
        with systemd (dnsmasq hands out the Shared addresses). Your password is asked once per
        change, and the networks stay after a restart.
      </span>
      <span v-else class="tab__hint">
        NAT works without setup. Shared and Bridged networks need socket_vmnet, a small helper that
        runs with administrator rights. Jellybean installs it for you; macOS asks for your password
        once per change.
      </span>
    </section>

    <p v-if="loading && !status" class="tab__hint">Checking…</p>
    <p v-else-if="status && !status.supported" class="tab__hint" data-test="vmnet-unsupported">
      Shared and Bridged networks can't be set up from the Flatpak: the sandbox can't change the
      host's network. NAT with port forwards works (Settings → Network of each VM). Install the .deb
      for Shared and Bridged.
    </p>

    <template v-else-if="status">
      <section v-if="status.linux" class="prefs__section" data-test="vmnet-linux">
        <h3 class="tab__label">This computer</h3>
        <ul class="net-checks">
          <li v-for="c in linuxChecks" :key="c.key" :data-test="`linux-check-${c.key}`">
            <MBadge :tone="c.tone">{{ c.badge }}</MBadge>
            <span
              ><strong>{{ c.title }}</strong> — {{ c.text }}</span
            >
          </li>
        </ul>
        <p v-if="status.linux.install_hint" class="tab__hint" data-test="linux-install-hint">
          Install what's missing in a terminal, then click Check again:
          <code>{{ status.linux.install_hint }}</code>
        </p>
      </section>

      <section v-else class="prefs__section" data-test="vmnet-binary">
        <h3 class="tab__label">socket_vmnet</h3>
        <p class="tab__hint">{{ binaryText }}</p>
        <div v-if="!binaryReady" class="prefs__actions">
          <MButton
            v-if="status.brew"
            variant="primary"
            :disabled="!!busy"
            data-test="vmnet-install"
            @click="installBinary"
          >
            {{ busy === 'install' ? 'Installing… (about a minute)' : 'Install socket_vmnet' }}
          </MButton>
          <span v-else class="tab__hint">
            Install <a href="https://brew.sh" target="_blank" rel="noreferrer">Homebrew</a> first,
            then come back here.
          </span>
        </div>
      </section>

      <section class="prefs__section" data-test="vmnet-shared">
        <h3 class="tab__label">Shared networks</h3>
        <span class="tab__hint">
          Private networks inside {{ host }}, each with its own subnet. {{ Host }} is the gateway
          and hands out addresses from the one after it up to the DHCP end. A Shared card picks one
          in Settings → Network.
        </span>
        <ul v-if="want.shared.length" class="net-list">
          <li
            v-for="(spec, i) in want.shared"
            :key="i"
            class="net-row net-row--shared"
            :data-test="`vmnet-shared-${i}`"
          >
            <div class="net-shared__head">
              <MTextInput
                v-model="spec.name"
                :aria-label="`Name of shared network ${i + 1}`"
                :maxlength="linux ? 12 : 20"
                :disabled="!sharedReady || !!busy"
                data-test="shared-name"
              />
              <MBadge v-if="sharedState(spec.name)" :tone="sharedState(spec.name)!.tone">
                {{ sharedState(spec.name)!.text }}
              </MBadge>
              <MBadge v-else tone="neutral">New</MBadge>
              <MIconButton
                :label="`Remove shared network ${spec.name}`"
                size="sm"
                :disabled="!!busy"
                :data-test="`shared-remove-${i}`"
                @click="removeShared(i)"
              >
                <Trash2 />
              </MIconButton>
            </div>
            <div class="net-shared__grid">
              <MTextInput
                v-model="spec.gateway"
                :label="linux ? 'Gateway' : 'Gateway (your Mac)'"
                placeholder="192.168.107.1"
                :maxlength="15"
                :disabled="!binaryReady || !!busy"
                data-test="shared-gateway"
              />
              <MTextInput
                v-model="spec.mask"
                label="Subnet mask"
                placeholder="255.255.255.0"
                :maxlength="15"
                :disabled="!binaryReady || !!busy"
                data-test="shared-mask"
              />
              <MTextInput
                v-model="spec.dhcp_end"
                label="DHCP range ends at"
                placeholder="192.168.107.254"
                :maxlength="15"
                :disabled="!binaryReady || !!busy"
                data-test="shared-dhcp-end"
              />
            </div>
            <span
              v-if="sharedIssues[i]"
              class="prefs__error"
              role="alert"
              :data-test="`shared-issue-${i}`"
            >
              {{ sharedIssues[i] }}
            </span>
            <span v-else class="tab__hint">{{ detailOf(spec) }}</span>
          </li>
        </ul>
        <p v-else class="tab__hint" data-test="vmnet-no-shared">No shared networks yet.</p>
        <div>
          <MButton
            size="sm"
            :disabled="!sharedReady || !!busy || want.shared.length >= 16"
            data-test="shared-add"
            @click="addShared"
          >
            <template #icon><Plus /></template>
            Add shared network
          </MButton>
        </div>
      </section>

      <section class="prefs__section" aria-live="polite">
        <h3 class="tab__label">Bridged networks</h3>
        <ul v-if="rows.length" class="net-list" data-test="vmnet-rows">
          <li
            v-for="row in rows"
            :key="row.key"
            class="net-row"
            :class="{ 'net-row--off': !row.available }"
            :data-test="`vmnet-row-${row.key}`"
          >
            <MToggle
              :model-value="wanted(row.key)"
              :aria-label="row.title"
              :disabled="!row.available || !binaryReady || !!busy"
              @update:model-value="setWanted(row.key, $event)"
            />
            <div class="net-row__text">
              <span class="net-row__title">{{ row.title }}</span>
              <span class="tab__hint">{{ row.detail }}</span>
            </div>
            <MBadge v-if="row.installed" :tone="row.running ? 'success' : 'warning'">
              {{ row.running ? 'Running' : 'Not answering' }}
            </MBadge>
          </li>
        </ul>
        <p v-else class="tab__hint">No network interfaces to bridge to.</p>
        <div class="prefs__actions">
          <MButton
            variant="primary"
            :disabled="!changed || hasIssues || !!busy"
            data-test="vmnet-apply"
            @click="applyWanted"
          >
            {{ busy === 'apply' ? 'Waiting for your password…' : 'Apply changes' }}
          </MButton>
          <MButton v-if="changed && !busy" variant="ghost" data-test="vmnet-revert" @click="reset">
            Revert
          </MButton>
          <MButton
            variant="ghost"
            :disabled="loading || !!busy"
            data-test="vmnet-refresh"
            @click="load"
          >
            <template #icon><RefreshCw /></template>
            Check again
          </MButton>
        </div>
        <span v-if="changed && !linux" class="tab__hint">macOS will ask for your password.</span>
        <span v-else-if="changed" class="tab__hint" data-test="vmnet-linux-apply-hint">
          You'll be asked for your password.
          <template v-if="newBridged.length">
            {{ newBridged.join(', ') }} {{ newBridged.length === 1 ? 'loses' : 'lose' }} its
            connection for a few seconds while the bridge takes over its address.
          </template>
        </span>
        <p v-if="notice" class="tab__hint" data-test="vmnet-notice">{{ notice }}</p>
      </section>

      <section v-if="status.daemons.length" class="prefs__section">
        <h3 class="tab__label">Remove</h3>
        <span v-if="linux" class="tab__hint">
          Stops every network above and removes Jellybean's bridges, dnsmasq settings, systemd units
          and bridge-helper list from this computer. VMs using them won't start until you set them
          up again.
        </span>
        <span v-else class="tab__hint">
          Stops every network above and removes socket_vmnet's copy and its launch daemons from this
          Mac. VMs using them won't start until you set them up again.
        </span>
        <div class="prefs__actions">
          <MButton :disabled="!!busy" data-test="vmnet-remove" @click="confirmRemove = true">
            Remove all…
          </MButton>
        </div>
      </section>
    </template>

    <p v-if="error" class="prefs__error" role="alert" data-test="vmnet-error">{{ error }}</p>

    <MConfirmDialog
      v-model:open="confirmRemove"
      title="Remove all networks?"
      message="VMs with a Shared or Bridged card won't start until you set the network up again."
      confirm-label="Remove"
      danger
      @confirm="remove"
    />
  </div>
</template>

<script lang="ts">
import { defineComponent } from 'vue'
import { mapActions, mapState } from 'pinia'
import { CircleHelp, Plus, RefreshCw, Trash2 } from 'lucide-vue-next'
import type { SharedNetworkSpec, VmnetDesired } from '../../bindings'
import { nextShared, sharedProblems } from '../../sharedNetworks'
import {
  copyDesired,
  sameDesired,
  sharedDaemon,
  sharedDetail,
  useNetworkStore,
} from '../../stores/network'
import MBadge from '../ui/MBadge.vue'
import MButton from '../ui/MButton.vue'
import MConfirmDialog from '../ui/MConfirmDialog.vue'
import MIconButton from '../ui/MIconButton.vue'
import MTextInput from '../ui/MTextInput.vue'
import MToggle from '../ui/MToggle.vue'
import MTooltip from '../ui/MTooltip.vue'

type Tone = 'success' | 'warning' | 'neutral'

/** Preferences → Network: shared and bridged networks, set up with one password. */
export default defineComponent({
  name: 'NetworkPrefs',
  components: {
    CircleHelp,
    MBadge,
    MButton,
    MConfirmDialog,
    MIconButton,
    MTextInput,
    MToggle,
    MTooltip,
    Plus,
    RefreshCw,
    Trash2,
  },
  data() {
    return {
      /** The edited networks; applied together so one password dialog covers every change. */
      want: { shared: [], bridged: [] } as VmnetDesired,
      confirmRemove: false,
    }
  },
  computed: {
    ...mapState(useNetworkStore, [
      'status',
      'loading',
      'busy',
      'error',
      'notice',
      'rows',
      'installed',
      'binaryReady',
      'sharedReady',
    ]),
    /** Linux (bridges through pkexec) rather than macOS (socket_vmnet). */
    linux(): boolean {
      return !!this.status?.linux
    },
    host(): string {
      return this.linux ? 'this computer' : 'your Mac'
    },
    Host(): string {
      return this.linux ? 'This computer' : 'Your Mac'
    },
    /** Ports this change bridges for the first time (their connection drops briefly). */
    newBridged(): string[] {
      return this.want.bridged.filter((p) => !this.installed.bridged.includes(p))
    },
    /** What Linux needs, one line each. */
    linuxChecks(): { key: string; title: string; text: string; tone: Tone; badge: string }[] {
      const l = this.status?.linux
      if (!l) return []
      const ok = (yes: boolean) => ({
        tone: (yes ? 'success' : 'warning') as Tone,
        badge: yes ? 'Ready' : 'Missing',
      })
      const fw = [
        l.firewalls.docker && 'Docker',
        l.firewalls.firewalld && 'firewalld',
        l.firewalls.ufw && 'ufw',
      ].filter(Boolean)
      const out = [
        {
          key: 'pkexec',
          title: 'Password prompt',
          text: l.pkexec ? 'pkexec asks for your password.' : 'pkexec is not installed.',
          ...ok(!!l.pkexec),
        },
        {
          key: 'dnsmasq',
          title: 'dnsmasq',
          text: l.dnsmasq
            ? 'Hands out addresses on Shared networks.'
            : 'Needed for Shared networks (Bridged works without it).',
          ...ok(!!l.dnsmasq),
        },
        {
          key: 'helper',
          title: 'Bridge helper',
          text: !l.helper
            ? 'qemu-bridge-helper was not found; it comes with QEMU.'
            : l.helper_setuid
              ? `${l.helper} lets VMs join the bridges.`
              : `${l.helper} is made setuid (for the kvm group) at the next Apply.`,
          tone: (l.helper ? (l.helper_setuid ? 'success' : 'neutral') : 'warning') as Tone,
          badge: l.helper ? (l.helper_setuid ? 'Ready' : 'Next Apply') : 'Missing',
        },
        {
          key: 'stack',
          title: 'Wired ports',
          text:
            l.stack === 'network_manager'
              ? 'Managed by NetworkManager: Bridged uses a NetworkManager bridge.'
              : l.stack === 'networkd'
                ? 'Managed by systemd-networkd: Bridged uses networkd files (DHCP on the bridge).'
                : 'Neither NetworkManager nor systemd-networkd runs, so Bridged is not available.',
          ...ok(!!l.stack),
        },
      ]
      if (l.helper && !l.helper_runnable)
        out.push({
          key: 'group',
          title: 'kvm group',
          text: "You're not in it, so VMs can't join the bridges. Run sudo usermod -aG kvm $USER, then log out and back in.",
          tone: 'warning' as Tone,
          badge: 'Missing',
        })
      if (fw.length)
        out.push({
          key: 'firewall',
          title: 'Firewall',
          text: `${fw.join(', ')} found: Jellybean lets its bridges' traffic through.`,
          tone: 'neutral' as Tone,
          badge: 'Noted',
        })
      return out
    },
    changed(): boolean {
      return !sameDesired(this.want, this.installed)
    },
    sharedIssues(): Record<number, string> {
      return sharedProblems(this.want.shared)
    },
    hasIssues(): boolean {
      return Object.keys(this.sharedIssues).length > 0
    },
    binaryText(): string {
      const s = this.status
      if (!s) return ''
      if (s.installed_version)
        return `Version ${s.installed_version} is set up and runs as root from a protected folder.`
      if (s.homebrew_version)
        return `Version ${s.homebrew_version} found in Homebrew. Turning a network on copies it to a protected folder.`
      return 'Not installed. Jellybean installs it with Homebrew (no password needed for this step).'
    },
  },
  watch: {
    /** After every load or change, the switches show what is installed. */
    installed: {
      handler() {
        this.reset()
      },
      immediate: true,
    },
  },
  mounted() {
    void this.load()
  },
  methods: {
    ...mapActions(useNetworkStore, ['load', 'apply', 'removeAll', 'installBinary']),
    wanted(key: string): boolean {
      return this.want.bridged.includes(key)
    },
    setWanted(key: string, on: boolean) {
      if (on) this.want.bridged = [...new Set([...this.want.bridged, key])]
      else this.want.bridged = this.want.bridged.filter((i) => i !== key)
    },
    /** Running / Not answering for an installed network; null for a new one. */
    sharedState(name: string): { tone: 'success' | 'warning'; text: string } | null {
      const d = sharedDaemon(this.status, name)
      if (!d) return null
      return d.running
        ? { tone: 'success', text: 'Running' }
        : { tone: 'warning', text: 'Not answering' }
    },
    detailOf(spec: SharedNetworkSpec): string {
      return sharedDetail(spec)
    },
    addShared() {
      this.want.shared.push(nextShared(this.want.shared))
    },
    removeShared(i: number) {
      this.want.shared.splice(i, 1)
    },
    reset() {
      this.want = copyDesired(this.installed)
    },
    async applyWanted() {
      const want = copyDesired(this.want)
      want.shared = want.shared.map((s) => ({
        name: s.name.trim(),
        gateway: s.gateway.trim(),
        mask: s.mask.trim(),
        dhcp_end: s.dhcp_end.trim(),
      }))
      await this.apply(want)
    },
    async remove() {
      this.confirmRemove = false
      await this.removeAll()
    },
  },
})
</script>

<style src="../settings/tabs/tab.css" scoped></style>
<style src="./prefs.css" scoped></style>
<style scoped>
.net-help {
  display: flex;
  align-items: center;
  gap: var(--space-2);
}
.net-help__icon {
  display: inline-flex;
  padding: 0;
  border: none;
  border-radius: var(--radius-full);
  background: none;
  color: var(--text-muted);
  cursor: help;
}
.net-help__icon:hover,
.net-help__icon:focus-visible {
  color: var(--text);
}
.net-help__icon svg {
  width: 16px;
  height: 16px;
}
.net-help__text p {
  margin: 0 0 var(--space-2);
}
.net-help__text p:last-child {
  margin-bottom: 0;
}
.net-list {
  display: flex;
  flex-direction: column;
  margin: 0;
  padding: 0;
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  list-style: none;
}
.net-row {
  display: flex;
  align-items: center;
  gap: var(--space-3);
  padding: var(--space-3) var(--space-4);
}
.net-row + .net-row {
  border-top: 1px solid var(--border);
}
.net-row--shared {
  flex-direction: column;
  align-items: stretch;
  gap: var(--space-2);
}
.net-shared__head {
  display: flex;
  align-items: center;
  gap: var(--space-3);
}
.net-shared__head > :first-child {
  flex: 0 1 200px;
}
.net-shared__head > :last-child {
  margin-left: auto;
}
.net-shared__grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: var(--space-3);
}
.net-checks {
  display: flex;
  flex-direction: column;
  gap: var(--space-2);
  margin: 0;
  padding: 0;
  list-style: none;
}
.net-checks li {
  display: flex;
  align-items: baseline;
  gap: var(--space-2);
}
.net-row--off .net-row__title {
  color: var(--text-muted);
}
.net-row__text {
  display: flex;
  flex: 1;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}
.net-row__title {
  font-weight: var(--weight-medium);
}
</style>
