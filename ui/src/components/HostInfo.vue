<template>
  <section class="host">
    <header class="head">
      <p class="muted">What Jellybean found on this computer.</p>
      <MButton size="sm" :loading="loading" data-test="host-refresh" @click="refresh">
        Check again
      </MButton>
    </header>

    <p v-if="error" class="card danger" role="alert">Host detection failed: {{ error.message }}</p>

    <p v-if="!info && loading" class="muted">Checking QEMU, accelerators and firmware…</p>

    <template v-if="info">
      <!-- QEMU missing or too old -->
      <div v-if="info.install_hint" class="card install" data-test="install-hint">
        <h2 v-if="!info.qemu_found">QEMU is not installed</h2>
        <h2 v-else>QEMU {{ versionLabel }} is too old</h2>
        <p>
          Jellybean runs virtual machines with QEMU {{ minVersion }} or later.
          {{ info.qemu_found ? 'Upgrade it' : 'Install it' }} from a terminal, then press
          <strong>Check again</strong>.
        </p>
        <div class="command">
          <code>{{ info.install_hint }}</code>
          <button class="btn small" data-test="copy-install" @click="copyHint">
            {{ copied ? 'Copied' : 'Copy' }}
          </button>
        </div>
      </div>

      <!-- QEMU -->
      <div v-if="info.qemu_found" class="card">
        <h2>QEMU {{ versionLabel }}</h2>
        <dl class="grid">
          <dt>qemu-system-aarch64</dt>
          <dd><PathValue :path="info.binaries.aarch64" /></dd>
          <dt>qemu-system-x86_64</dt>
          <dd><PathValue :path="info.binaries.x86_64" /></dd>
          <dt>qemu-img</dt>
          <dd><PathValue :path="info.binaries.img" /></dd>
        </dl>
      </div>

      <!-- Guest architectures -->
      <div class="cards">
        <div
          v-for="guest in info.guests"
          :key="guest.arch"
          class="card guest"
          :class="guest.arch"
          :data-test="`guest-${guest.arch}`"
        >
          <div class="guest-head">
            <span class="dot" />
            <h2>{{ archLabel(guest.arch) }} guests</h2>
            <span
              class="badge"
              :class="guest.native ? 'native' : 'emulated'"
              :title="
                guest.native
                  ? 'Runs on the hypervisor at near-native speed'
                  : 'Runs under QEMU TCG emulation (slower)'
              "
            >
              {{ guest.binary ? (guest.native ? 'Native' : 'Emulated') : 'Unavailable' }}
            </span>
          </div>
          <p v-if="!guest.binary" class="muted">
            {{ guest.arch === 'aarch64' ? 'qemu-system-aarch64' : 'qemu-system-x86_64' }}
            not found.
          </p>
          <p v-else class="accels">
            Accelerators:
            <span v-for="a in guest.accelerators" :key="a" class="chip">{{ a }}</span>
            <span v-if="guest.accelerators.length === 0" class="muted">none</span>
          </p>
          <p v-if="guest.error" class="warn-text">{{ guest.error }}</p>
        </div>
      </div>

      <!-- Firmware -->
      <div v-if="info.qemu_found" class="card">
        <h2>UEFI firmware</h2>
        <ul class="list">
          <li v-for="f in info.firmware.files" :key="f.file_name">
            <span v-if="f.path" class="ok-text">✓</span>
            <span v-else-if="f.optional" class="muted">–</span>
            <span v-else class="warn-text">!</span>
            <code>{{ f.file_name }}</code>
            <span class="muted">
              {{ f.path ?? (f.optional ? 'optional (Secure Boot), not found' : 'not found') }}
            </span>
          </li>
        </ul>
      </div>

      <!-- Optional tools -->
      <div v-if="info.qemu_found" class="card" data-test="tools">
        <h2>Optional tools</h2>
        <ul class="list">
          <li>
            <span :class="info.swtpm ? 'ok-text' : 'warn-text'">{{ info.swtpm ? '✓' : '!' }}</span>
            <code>swtpm</code>
            <span v-if="info.swtpm" class="muted">{{ info.swtpm }}</span>
            <span v-else class="muted" data-test="swtpm-missing">
              not found: software TPM for Windows 11 guests.
              <template v-if="swtpmCommand">
                Install with <code>{{ swtpmCommand }}</code>
              </template>
            </span>
          </li>
        </ul>
      </div>

      <!-- Resources -->
      <div class="card">
        <h2>Resources</h2>
        <dl class="grid">
          <dt>Host</dt>
          <dd data-test="host-os">
            {{ info.os_description || info.os }} ·
            {{ info.host_arch ? archLabel(info.host_arch) : 'unknown CPU' }}
            <span v-if="info.cpu_model" class="muted">({{ info.cpu_model }})</span>
          </dd>
          <dt>CPUs</dt>
          <dd>
            {{ info.resources.cpu_count }} logical
            <span v-if="info.resources.physical_cores" class="muted">
              ({{ info.resources.physical_cores }} physical)
            </span>
          </dd>
          <dt>Memory</dt>
          <dd>{{ formatMib(info.resources.memory_mib) }}</dd>
          <dt>Free disk</dt>
          <dd>
            {{ formatMib(info.resources.disk_free_mib) }}
            <span class="muted">for {{ info.resources.library_dir }}</span>
          </dd>
        </dl>
      </div>

      <!-- Warnings -->
      <div v-if="info.warnings.length && info.qemu_found" class="card warn" data-test="warnings">
        <h2>Warnings</h2>
        <ul>
          <li v-for="w in info.warnings" :key="w">{{ w }}</li>
        </ul>
      </div>
    </template>
  </section>
</template>

<script lang="ts">
import { defineComponent } from 'vue'
import { mapActions, mapState } from 'pinia'
import { useVmsStore } from '../stores/vms'
import { archLabel, copyText, formatMib } from '../format'
import PathValue from './PathValue.vue'
import MButton from './ui/MButton.vue'
import { packageCommand } from './shell/setupChecks'

export default defineComponent({
  name: 'HostInfo',
  components: { MButton, PathValue },
  data() {
    return { copied: false }
  },
  computed: {
    ...mapState(useVmsStore, {
      info: 'hostInfo',
      loading: 'hostLoading',
      error: 'hostError',
      versionLabel: 'hostVersionLabel',
    }),
    swtpmCommand(): string | null {
      return this.info ? packageCommand(this.info, 'swtpm') : null
    },
    minVersion(): string {
      const v = this.info?.min_version
      return v ? `${v.major}.${v.minor}` : ''
    },
  },
  mounted() {
    if (!this.info) void this.refresh()
  },
  methods: {
    ...mapActions(useVmsStore, { refresh: 'loadHost' }),
    archLabel,
    formatMib,
    async copyHint() {
      if (!this.info?.install_hint) return
      await copyText(this.info.install_hint)
      this.copied = true
      setTimeout(() => (this.copied = false), 1500)
    },
  },
})
</script>

<style scoped>
.host {
  display: flex;
  flex-direction: column;
  gap: 16px;
}
.head {
  display: flex;
  justify-content: space-between;
  align-items: flex-start;
}
h1 {
  margin: 0 0 4px;
}
h2 {
  font-size: 15px;
  margin: 0 0 10px;
}
.muted {
  color: var(--muted);
}
.card {
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: var(--radius);
  padding: 16px 18px;
  margin: 0;
}
.cards {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
  gap: 16px;
}
.card.install {
  border-color: var(--warn);
}
.card.warn {
  border-color: var(--warn);
}
.card.danger {
  border-color: var(--danger);
  color: var(--danger);
}
.card.warn ul {
  margin: 0;
  padding-left: 18px;
}
.btn {
  font: inherit;
  padding: 6px 14px;
  border-radius: 8px;
  cursor: pointer;
  border: 1px solid var(--border);
  background: var(--surface);
  color: var(--text);
}
.btn:disabled {
  opacity: 0.6;
  cursor: default;
}
.btn.small {
  padding: 3px 10px;
  font-size: 12px;
}
.command {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  background: var(--bg);
  border-radius: 8px;
  padding: 8px 12px;
}
.grid {
  display: grid;
  grid-template-columns: 170px 1fr;
  gap: 6px 12px;
  margin: 0;
}
.grid dt {
  color: var(--muted);
}
.grid dd {
  margin: 0;
  word-break: break-all;
}
.guest {
  border-top: 4px solid var(--accent);
}
.guest.aarch64 {
  --accent: var(--accent-arm);
}
.guest.x86_64 {
  --accent: var(--accent-x86);
}
.guest-head {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 8px;
}
.guest-head h2 {
  margin: 0;
  flex: 1;
}
.dot {
  width: 10px;
  height: 10px;
  border-radius: 50%;
  background: var(--accent);
}
.badge {
  font-size: 12px;
  font-weight: 600;
  padding: 2px 10px;
  border-radius: 999px;
}
.badge.native {
  background: color-mix(in srgb, var(--ok) 18%, transparent);
  color: var(--ok);
}
.badge.emulated {
  background: color-mix(in srgb, var(--warn) 18%, transparent);
  color: var(--warn);
}
.accels {
  margin: 0;
}
.chip {
  display: inline-block;
  margin-left: 6px;
  padding: 1px 8px;
  border-radius: 6px;
  background: var(--bg);
  font-family: ui-monospace, Menlo, monospace;
  font-size: 12px;
}
.list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.list li {
  display: flex;
  gap: 10px;
  align-items: baseline;
  flex-wrap: wrap;
}
.ok-text {
  color: var(--ok);
  font-weight: 700;
}
.warn-text {
  color: var(--warn);
}
</style>
