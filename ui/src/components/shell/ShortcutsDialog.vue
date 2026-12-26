<template>
  <MDialog
    :open="open"
    title="Keyboard shortcuts"
    size="lg"
    @update:open="$emit('update:open', $event)"
  >
    <div class="shortcuts">
      <section v-for="group in groups" :key="group.title" class="shortcuts__group">
        <h3 class="shortcuts__title">{{ group.title }}</h3>
        <dl class="shortcuts__list">
          <template v-for="item in group.items" :key="item.keys">
            <dt class="shortcuts__keys">
              <kbd>{{ label(item) }}</kbd>
            </dt>
            <dd class="shortcuts__action">{{ item.action }}</dd>
          </template>
        </dl>
      </section>
    </div>
  </MDialog>
</template>

<script lang="ts">
import { defineComponent } from 'vue'
import MDialog from '../ui/MDialog.vue'
import { SHORTCUT_GROUPS, type Shortcut } from '../../shortcuts'
import { isMac, keyLabel } from '../../platform'

/** Help → Keyboard Shortcuts: every shortcut, grouped. */
export default defineComponent({
  name: 'ShortcutsDialog',
  components: { MDialog },
  props: {
    open: { type: Boolean, required: true },
  },
  emits: {
    'update:open': (value: boolean) => typeof value === 'boolean',
  },
  data() {
    return { groups: SHORTCUT_GROUPS, mac: isMac() }
  },
  methods: {
    /** The keys as this platform spells them. */
    label(item: Shortcut): string {
      return !this.mac && item.otherKeys ? item.otherKeys : keyLabel(item.keys, this.mac)
    },
  },
})
</script>

<style scoped>
.shortcuts {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(300px, 1fr));
  gap: var(--space-5) var(--space-6);
  align-items: start;
}
.shortcuts__title {
  margin: 0 0 var(--space-2);
  color: var(--text-muted);
  font-size: var(--text-xs);
  font-weight: var(--weight-medium);
  letter-spacing: 0.04em;
  text-transform: uppercase;
}
.shortcuts__list {
  display: grid;
  grid-template-columns: max-content 1fr;
  gap: var(--space-2) var(--space-4);
  margin: 0;
}
.shortcuts__keys {
  text-align: right;
}
.shortcuts__keys kbd {
  padding: 1px 6px;
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
  background: var(--surface-sunken, var(--surface));
  font-family: var(--font-mono);
  font-size: var(--text-sm);
}
.shortcuts__action {
  margin: 0;
}
</style>
