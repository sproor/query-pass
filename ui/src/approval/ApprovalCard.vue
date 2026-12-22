<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, useTemplateRef } from 'vue'

import type { Card } from '../api/approval'
import SafeText from '../components/SafeText.vue'
import EnvironmentBadge from '../components/EnvironmentBadge.vue'
import { minutes } from '../text'

const props = defineProps<{ card: Card }>()
const emit = defineEmits<{ answer: [approve: boolean] }>()

/** A click that was meant for something else must not approve. Rust checks it as well. */
const LOCKED_MS = 1000
const isLocked = ref(true)
const lock = setTimeout(() => (isLocked.value = false), LOCKED_MS)

/** Whether a part of the statement was never in sight. */
const isUnread = ref(false)
const statement = useTemplateRef('statement')
let watcher: ResizeObserver | null = null

function look() {
  const box = statement.value
  if (!box) return
  isUnread.value = box.scrollTop + box.clientHeight < box.scrollHeight - 4
  // Once read, it stays read.
  if (!isUnread.value) watcher?.disconnect()
}

onMounted(() => {
  watcher = new ResizeObserver(look)
  watcher.observe(statement.value!)
  look()
})
onBeforeUnmount(() => {
  clearTimeout(lock)
  watcher?.disconnect()
})

const ENDS: Record<Exclude<Card['state'], 'waiting'>, string> = {
  approved: 'You approved it.',
  refused: 'You refused it.',
  expired: 'The time is over. The agent was refused.',
  cancelled: 'The agent does not wait any more.',
}
const lines = computed(() => props.card.sql.split('\n').length)
let isRead = false
function onScroll() {
  if (isRead) return
  look()
  isRead = !isUnread.value
}
</script>

<template>
  <article :class="card.state">
    <h1>An AI agent wants to read from <EnvironmentBadge environment="prod" /></h1>

    <dl>
      <!-- Agents choose their names, so a name proves nothing. -->
      <dt>Calls itself</dt>
      <dd>“<SafeText :text="card.agent" is-name />”</dd>
      <dt>Server</dt>
      <dd>
        <strong>{{ card.connection }}</strong>{{ ' ' }}
        <span class="muted">
          {{ card.server }}<template v-if="card.tunnel"> through {{ card.tunnel }}</template>
        </span>
      </dd>
      <dt>Tables</dt>
      <dd v-if="card.tables.length > 0">
        <template v-for="(table, index) in card.tables" :key="table"
          ><template v-if="index > 0">, </template><SafeText :text="table"
        /></template>
      </dd>
      <dd v-else>None</dd>
      <dt>Personal data</dt>
      <dd v-if="card.isUnmasked" class="danger">
        Masking is off: the agent will see REAL values.
      </dd>
      <dd v-else-if="card.touchesMasked">
        Hidden from the agent. This query uses such columns.
      </dd>
      <dd v-else>Hidden from the agent. This query uses no column that the rules hide.</dd>
    </dl>

    <pre
      ref="statement"
      tabindex="0"
      aria-label="SQL"
      @scroll="onScroll"
    ><SafeText :text="card.sql" /></pre>

    <footer v-if="card.state === 'waiting'">
      <p>
        <strong class="time">{{ minutes(card.leftMs) }}</strong>
        <span v-if="isUnread" class="danger">
          The statement has {{ lines }} lines. Scroll to its end to approve it.
        </span>
        <span v-else class="muted">The query can only read. No answer is a refusal.</span>
      </p>
      <button type="button" @click="emit('answer', false)">Refuse</button>
      <button
        type="button"
        class="approve"
        :disabled="isLocked || isUnread"
        @click="emit('answer', true)"
      >
        Approve
      </button>
    </footer>
    <footer v-else>
      <p>{{ ENDS[card.state] }}</p>
    </footer>
  </article>
</template>

<style scoped>
article {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 10px;
  padding: 14px 16px;
  border: 1px solid var(--line);
  border-top: 5px solid var(--prod);
  border-radius: 8px;
  background: var(--panel);
}

article:not(.waiting) {
  border-top-color: var(--line);
}

article:not(.waiting) > :not(footer) {
  opacity: 0.55;
}

h1 {
  overflow-wrap: anywhere;
  font-size: 17px;
}

dl {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  gap: 3px 14px;
  margin: 0;
}

dt {
  color: var(--muted);
}

dd {
  margin: 0;
  max-height: 6.5em;
  overflow: auto;
  overflow-wrap: anywhere;
}

pre {
  margin: 0;
  max-height: 240px;
  padding: 10px;
  overflow: auto;
  border: 1px solid var(--line);
  border-radius: 6px;
  background: var(--soft);
  font: 13px/1.5 var(--mono);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

footer {
  display: flex;
  gap: 8px;
  align-items: center;
}

footer p {
  margin-right: auto;
}

.time {
  display: inline-block;
  min-width: 3em;
  font-variant-numeric: tabular-nums;
}

.danger {
  color: var(--danger);
  font-weight: 600;
}

.approve {
  border-color: var(--prod);
  background: var(--prod);
  color: var(--on-prod);
}
</style>
