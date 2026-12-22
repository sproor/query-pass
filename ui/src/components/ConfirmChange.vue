<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, useTemplateRef } from 'vue'

import type { Confirmation, Warning } from '../api/query'
import TargetLine from './TargetLine.vue'

const props = defineProps<{ confirmation: Confirmation }>()
const emit = defineEmits<{ confirm: []; cancel: [] }>()

const dialog = useTemplateRef('dialog')
const cancel = useTemplateRef('cancel')

/** The second click of a double click must not confirm what the first one has opened. */
const LOCKED_MS = 500
const isLocked = ref(true)

const WARNINGS: Record<Warning, string> = {
  noWhere: 'There is no WHERE: every row of the table is affected.',
  drop: 'DROP deletes for good, with everything inside.',
  truncate: 'TRUNCATE deletes every row and cannot be undone.',
  routine: 'Several statements stand inside. They run each time it is used, and the app does not check them.',
  hiddenCode: 'A comment like /*! … */ holds code that the server runs and the app does not check.',
}

const place = computed(() => (props.confirmation.target.environment === 'prod' ? 'Prod' : 'Local'))
const title = computed(() =>
  props.confirmation.reason === 'change'
    ? `Run this change on ${place.value}?`
    : `Run this on ${place.value}?`,
)

onMounted(() => {
  dialog.value?.showModal()
  cancel.value?.focus()
})
const lock = setTimeout(() => (isLocked.value = false), LOCKED_MS)
onBeforeUnmount(() => clearTimeout(lock))

/** The Enter that has started the query may still be held down. */
function ignoreRepeated(event: KeyboardEvent) {
  if (event.repeat) event.preventDefault()
}
</script>

<template>
  <dialog
    ref="dialog"
    :class="confirmation.target.environment"
    aria-labelledby="confirm-title"
    @cancel.prevent="emit('cancel')"
    @keydown.enter="ignoreRepeated"
  >
    <h2 id="confirm-title">{{ title }}</h2>
    <TargetLine :target="confirmation.target" />

    <p v-if="confirmation.reason === 'unprovenRead'">
      It looks like a read, but the app cannot prove that it changes nothing:
      {{ confirmation.doubt }}.
      <template v-if="confirmation.target.serverIsReadOnly">The server is read-only.</template>
    </p>
    <p v-else-if="confirmation.reason === 'unreadable'">
      The app cannot read this statement, so it may be a change: {{ confirmation.doubt }}.
    </p>

    <ul v-if="confirmation.warnings.length > 0" role="alert">
      <li v-for="warning in confirmation.warnings" :key="warning">{{ WARNINGS[warning] }}</li>
    </ul>
    <pre tabindex="0" aria-label="SQL">{{ confirmation.sql }}</pre>

    <div class="actions">
      <button ref="cancel" type="button" @click="emit('cancel')">Cancel</button>
      <button type="button" class="run" :disabled="isLocked" @click="emit('confirm')">
        Run on {{ place }}
      </button>
    </div>
  </dialog>
</template>

<style scoped>
dialog {
  width: min(800px, 90vw);
  max-height: 85vh;
  padding: 20px;
  border: 1px solid var(--line);
  border-top: 6px solid var(--good);
  border-radius: 8px;
  background: var(--panel);
  color: var(--text);
}

dialog[open] {
  display: flex;
  flex-direction: column;
  gap: 14px;
}

dialog.prod {
  border-top-color: var(--prod);
}

dialog::backdrop {
  background: rgb(0 0 0 / 45%);
}

ul {
  margin: 0;
  padding: 10px 12px 10px 28px;
  border: 2px solid var(--danger);
  border-radius: 6px;
  color: var(--danger);
  font-weight: 600;
}

pre {
  flex: 0 1 auto;
  min-height: 60px;
  margin: 0;
  padding: 10px;
  overflow: auto;
  border: 1px solid var(--line);
  border-radius: 6px;
  background: var(--soft);
  font: 13px/1.5 var(--mono);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

.actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}

.run {
  border-color: var(--good);
  background: var(--good);
  color: var(--on-good);
}

.prod .run {
  border-color: var(--prod);
  background: var(--prod);
  color: var(--on-prod);
}
</style>
