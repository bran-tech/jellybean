<template>
  <div class="setup" :class="{ 'setup--compact': compact }" data-test="setup">
    <ul class="setup__list" aria-label="Setup">
      <li
        v-for="item in shown"
        :key="item.id"
        class="setup__item"
        :class="`setup__item--${tone(item)}`"
        :data-test="`setup-${item.id}`"
      >
        <span class="setup__icon" aria-hidden="true">
          <CircleCheck v-if="item.status === 'ok'" />
          <CircleAlert v-else-if="item.required" />
          <CircleDashed v-else />
        </span>
        <div class="setup__text">
          <span class="setup__title">
            {{ item.title }}
            <span class="setup__status">{{ statusLabel(item) }}</span>
          </span>
          <span class="setup__detail">{{ item.detail }}</span>
          <span v-if="item.status !== 'ok' && item.command" class="setup__command">
            <code :data-test="`setup-command-${item.id}`">{{ item.command }}</code>
            <MButton
              size="sm"
              :aria-label="`Copy the command for ${item.title}`"
              :data-test="`setup-copy-${item.id}`"
              @click="copy(item)"
            >
              <template #icon><Check v-if="copied === item.id" /><Copy v-else /></template>
              {{ copied === item.id ? 'Copied' : 'Copy' }}
            </MButton>
          </span>
        </div>
      </li>
    </ul>
    <div class="setup__footer">
      <p v-if="needsBrew" class="setup__hint">
        Run the commands in Terminal. No Homebrew yet? Install it from
        <a href="https://brew.sh" target="_blank" rel="noreferrer">brew.sh</a> first.
      </p>
      <p v-else-if="hasCommands" class="setup__hint" data-test="setup-terminal-hint">
        Run the commands in a terminal, then click Check again.
      </p>
      <MButton
        :variant="blocked ? 'primary' : 'secondary'"
        size="sm"
        :loading="checking"
        data-test="recheck"
        @click="$emit('recheck')"
      >
        <template #icon><RefreshCw /></template>
        Check again
      </MButton>
    </div>
  </div>
</template>

<script lang="ts">
import { defineComponent, type PropType } from 'vue'
import { Check, CircleAlert, CircleCheck, CircleDashed, Copy, RefreshCw } from 'lucide-vue-next'
import MButton from '../ui/MButton.vue'
import { copyText } from '../../format'
import { setupBlocked, type SetupItem } from './setupChecks'

/**
 * What Jellybean needs from this computer (QEMU, its UEFI firmware, KVM on Linux, swtpm for
 * Windows 11), each
 * with its state and, when missing, the command that installs it. `compact` lists only what
 * is missing.
 */
export default defineComponent({
  name: 'SetupChecklist',
  components: { Check, CircleAlert, CircleCheck, CircleDashed, Copy, MButton, RefreshCw },
  props: {
    items: { type: Array as PropType<SetupItem[]>, required: true },
    checking: { type: Boolean, default: false },
    compact: { type: Boolean, default: false },
  },
  emits: ['recheck'],
  data() {
    return { copied: null as string | null }
  },
  computed: {
    shown(): SetupItem[] {
      return this.compact ? this.items.filter((i) => i.status !== 'ok') : this.items
    },
    blocked(): boolean {
      return setupBlocked(this.items)
    },
    needsBrew(): boolean {
      return this.shown.some((i) => i.status !== 'ok' && i.command?.startsWith('brew '))
    },
    hasCommands(): boolean {
      return this.shown.some((i) => i.status !== 'ok' && i.command)
    },
  },
  methods: {
    tone(item: SetupItem): 'ok' | 'error' | 'optional' {
      if (item.status === 'ok') return 'ok'
      return item.required ? 'error' : 'optional'
    },
    statusLabel(item: SetupItem): string {
      if (item.status === 'ok') return 'Ready'
      if (item.statusText) return item.statusText
      if (item.status === 'old') return 'Too old'
      return item.required ? 'Missing' : 'Not installed'
    },
    async copy(item: SetupItem) {
      if (!item.command) return
      await copyText(item.command)
      this.copied = item.id
      setTimeout(() => {
        if (this.copied === item.id) this.copied = null
      }, 1500)
    },
  },
})
</script>

<style scoped>
.setup {
  display: flex;
  flex-direction: column;
  gap: var(--space-3);
  width: min(560px, 100%);
  text-align: left;
}
.setup__list {
  display: flex;
  flex-direction: column;
  margin: 0;
  padding: 0;
  border: 1px solid var(--border);
  border-radius: var(--radius);
  background: var(--surface);
  list-style: none;
}
.setup__item {
  display: flex;
  gap: var(--space-3);
  padding: var(--space-3) var(--space-4);
}
.setup__item + .setup__item {
  border-top: 1px solid var(--border);
}
.setup__icon {
  display: flex;
  flex: none;
  padding-top: 2px;
}
.setup__icon svg {
  width: 18px;
  height: 18px;
}
.setup__item--ok .setup__icon {
  color: var(--success);
}
.setup__item--error .setup__icon {
  color: var(--danger);
}
.setup__item--optional .setup__icon {
  color: var(--text-muted);
}
.setup__text {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
  flex: 1;
}
.setup__title {
  display: flex;
  align-items: baseline;
  gap: var(--space-2);
  font-weight: var(--weight-medium);
}
.setup__status {
  color: var(--text-muted);
  font-size: var(--text-sm);
  font-weight: normal;
}
.setup__item--error .setup__status {
  color: var(--danger);
}
.setup__detail {
  color: var(--text-muted);
  font-size: var(--text-sm);
  overflow-wrap: anywhere;
}
.setup__command {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  margin-top: var(--space-2);
}
.setup__command code {
  flex: 1;
  padding: 6px var(--space-2);
  border-radius: var(--radius-sm);
  background: var(--surface-sunken);
  user-select: all;
}
.setup__footer {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: var(--space-3);
}
.setup__hint {
  flex: 1;
  margin: 0;
  color: var(--text-muted);
  font-size: var(--text-sm);
}
.setup__hint a {
  color: var(--accent);
}
</style>
