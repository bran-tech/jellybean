<template>
  <div v-if="prefs" class="tab">
    <section class="prefs__section">
      <h3 class="tab__label">QEMU folder</h3>
      <div class="prefs__path" data-test="qemu-dir">
        <span v-if="prefs.qemu_dir">{{ prefs.qemu_dir }}</span>
        <span v-else>Automatic</span>
      </div>
      <span class="tab__hint">
        Automatic looks in your <code>PATH</code>, then <code>{{ fallbackDirs[0] }}</code> and
        <code>{{ fallbackDirs[1] }}</code>. Choose a folder holding
        <code>qemu-system-aarch64</code>, <code>qemu-system-x86_64</code> and
        <code>qemu-img</code> to use another QEMU; it is searched first.
      </span>
      <div class="prefs__actions">
        <MButton data-test="qemu-choose" @click="choose">Choose…</MButton>
        <MButton v-if="prefs.qemu_dir" variant="ghost" data-test="qemu-auto" @click="setDir(null)">
          Use automatic
        </MButton>
      </div>
      <p v-if="error" class="prefs__error" role="alert" data-test="qemu-error">{{ error }}</p>
    </section>

    <section class="prefs__section" aria-live="polite">
      <h3 class="tab__label">Found</h3>
      <p v-if="hostLoading" class="tab__hint">Checking…</p>
      <template v-else-if="hostInfo">
        <p v-if="!hostInfo.qemu_found" class="prefs__error" data-test="qemu-found">
          No QEMU found{{ prefs.qemu_dir ? ' in that folder or the usual places' : '' }}.
        </p>
        <dl v-else class="qemu__found" data-test="qemu-found">
          <dt>Version</dt>
          <dd>
            {{ hostVersionLabel }}
            <span v-if="!hostInfo.version_supported" class="prefs__error">(too old)</span>
          </dd>
          <dt>ARM</dt>
          <dd>{{ hostInfo.binaries.aarch64 ?? '—' }}</dd>
          <dt>x86_64</dt>
          <dd>{{ hostInfo.binaries.x86_64 ?? '—' }}</dd>
          <dt>qemu-img</dt>
          <dd>{{ hostInfo.binaries.img ?? '—' }}</dd>
        </dl>
      </template>
    </section>
  </div>
</template>

<script lang="ts">
import { defineComponent } from 'vue'
import { mapActions, mapState } from 'pinia'
import { open } from '@tauri-apps/plugin-dialog'
import { usePrefsStore } from '../../stores/prefs'
import { useVmsStore } from '../../stores/vms'
import MButton from '../ui/MButton.vue'

/** Which QEMU Jellybean uses. */
export default defineComponent({
  name: 'QemuPrefs',
  components: { MButton },
  computed: {
    ...mapState(usePrefsStore, ['prefs', 'error']),
    ...mapState(useVmsStore, ['hostInfo', 'hostLoading', 'hostVersionLabel']),
    /** Where Automatic looks after PATH (see `default_fallbacks` in host/binaries.rs). */
    fallbackDirs(): [string, string] {
      return this.hostInfo && this.hostInfo.os !== 'macos'
        ? ['/usr/bin', '/usr/local/bin']
        : ['/opt/homebrew/bin', '/usr/local/bin']
    },
  },
  methods: {
    ...mapActions(usePrefsStore, { savePrefs: 'update' }),
    ...mapActions(useVmsStore, ['loadHost']),
    async choose() {
      const dir = await open({ multiple: false, directory: true, title: 'Folder with QEMU' })
      if (typeof dir === 'string') await this.setDir(dir)
    },
    async setDir(dir: string | null) {
      // Detect again with the new folder (the backend reads it on every detection).
      if (await this.savePrefs({ qemu_dir: dir })) await this.loadHost()
    },
  },
})
</script>

<style src="../settings/tabs/tab.css" scoped></style>
<style src="./prefs.css" scoped></style>
<style scoped>
.qemu__found {
  display: grid;
  grid-template-columns: max-content minmax(0, 1fr);
  gap: var(--space-1) var(--space-4);
  margin: 0;
  font-size: var(--text-sm);
}
.qemu__found dt {
  color: var(--text-muted);
}
.qemu__found dd {
  margin: 0;
  font-family: var(--font-mono);
  overflow-wrap: anywhere;
}
</style>
