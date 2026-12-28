<script setup lang="ts">
import { onBeforeUnmount, ref } from 'vue'

import type { Answer, Card } from '../api/approval'
import SafeText from '../components/SafeText.vue'
import StatementText from '../components/StatementText.vue'
import EnvironmentBadge from '../components/EnvironmentBadge.vue'
import { minutes } from '../text'

const props = defineProps<{ card: Card }>()
const emit = defineEmits<{ answer: [answer: Answer] }>()

/** A click that was meant for something else must not approve. Rust checks it as well. */
const LOCKED_MS = 1000
const isLocked = ref(true)
const lock = setTimeout(() => (isLocked.value = false), LOCKED_MS)

const isUnread = ref(false)
/** Not everything unusual in it is marked, so nobody can judge it. */
const isUnclear = ref(false)

onBeforeUnmount(() => clearTimeout(lock))

const ENDS: Record<Exclude<Card['state'], 'waiting'>, string> = {
  approved: 'You approved it.',
  allowed: 'You allowed this agent to read here without asking.',
  refused: 'You refused it.',
  expired: 'The time is over. The agent was refused.',
  cancelled: 'The agent does not wait any more.',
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

    <StatementText
      :sql="card.sql"
      @unread="isUnread = $event"
      @unclear="isUnclear = $event"
    />

    <footer v-if="card.state === 'waiting'">
      <p>
        <strong class="time">{{ minutes(card.leftMs) }}</strong>
        <span v-if="isUnclear" class="danger">It cannot be approved.</span>
        <span v-else class="muted">The query can only read. No answer is a refusal.</span>
      </p>
      <button type="button" @click="emit('answer', 'refuse')">Refuse</button>
      <button
        type="button"
        class="approve"
        :disabled="isLocked || isUnread || isUnclear"
        @click="emit('answer', 'approve')"
      >
        Approve
      </button>
      <!-- Far from the other two: it is about more than this query. -->
      <div class="hour">
        <button
          type="button"
          :disabled="isLocked || isUnread || isUnclear"
          @click="emit('answer', 'approveForAnHour')"
        >
          Approve and don’t ask for 1 hour
        </button>
        <span class="muted">
          This agent then reads everything on <strong>{{ card.connection }}</strong> without a
          question, also what waits here already. While masking is off it gets real values. It still
          cannot change anything.
        </span>
      </div>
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

footer {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  align-items: center;
}

.hour {
  display: flex;
  flex-wrap: wrap;
  gap: 6px 12px;
  align-items: center;
  width: 100%;
  padding-top: 10px;
  border-top: 1px solid var(--line);
  font-size: 13px;
}

.hour button {
  flex: none;
}

.hour span {
  flex: 1 1 280px;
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
