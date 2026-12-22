<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, useTemplateRef, watch } from 'vue'

import { pieces } from '../text'
import SafeText from './SafeText.vue'

/**
 * The statement in every window that asks whether it may run. The windows say why they do not
 * let the user agree: with `unread` while a part of it was never in sight, and with `unclear`
 * when it holds so many unusual characters that not all of them are marked.
 */
const props = defineProps<{ sql: string }>()
const emit = defineEmits<{ unread: [boolean]; unclear: [boolean] }>()

const box = useTemplateRef('box')
const isUnread = ref(false)
const isUnclear = computed(() => pieces(props.sql).isCut)
const lines = computed(() => props.sql.split('\n').length)
let watcher: ResizeObserver | null = null

/** Once read, it stays read. */
function look() {
  const element = box.value
  if (!element || !watcher) return
  isUnread.value = element.scrollTop + element.clientHeight < element.scrollHeight - 4
  if (isUnread.value) return
  watcher.disconnect()
  watcher = null
}

watch(isUnread, (isUnread) => emit('unread', isUnread))
watch(isUnclear, (isUnclear) => emit('unclear', isUnclear), { immediate: true })
onMounted(() => {
  watcher = new ResizeObserver(look)
  watcher.observe(box.value!)
  look()
})
onBeforeUnmount(() => watcher?.disconnect())
</script>

<template>
  <pre ref="box" tabindex="0" aria-label="SQL" @scroll="look"><SafeText :text="sql" /></pre>
  <p v-if="isUnclear" class="danger">
    It holds more than 500 unusual characters. Those after them are not marked.
  </p>
  <p v-if="isUnread" class="danger">
    The statement has {{ lines }} {{ lines === 1 ? 'line' : 'lines' }}. Scroll to its end first.
  </p>
</template>

<style scoped>
pre {
  flex: 0 1 auto;
  min-height: 60px;
  max-height: 240px;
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

p {
  margin: 0;
}

.danger {
  color: var(--danger);
  font-weight: 600;
}
</style>
