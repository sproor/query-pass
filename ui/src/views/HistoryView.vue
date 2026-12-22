<script setup lang="ts">
import { ref, watch } from 'vue'

import { toCommandError } from '../api/connections'
import { listHistory, type HistoryEntry } from '../api/query'
import EnvironmentBadge from '../components/EnvironmentBadge.vue'
import SafeText from '../components/SafeText.vue'

const emit = defineEmits<{ open: [sql: string] }>()

const PAGE = 100
const OUTCOMES: Record<HistoryEntry['outcome'], string> = {
  succeeded: 'Done',
  failed: 'Failed',
  stopped: 'Stopped',
  unknown: 'Result unknown',
}

const text = ref('')
const entries = ref<HistoryEntry[]>([])
const hasMore = ref(false)
const error = ref('')
/** An answer to an older search must not replace a newer one. */
let asked = 0

async function load(before: number | null) {
  const request = ++asked
  try {
    const found = await listHistory(text.value.trim(), before)
    if (request !== asked) return
    entries.value = before === null ? found : [...entries.value, ...found]
    hasMore.value = found.length === PAGE
    error.value = ''
  } catch (failure) {
    if (request === asked) error.value = toCommandError(failure).message
  }
}

watch(text, () => load(null), { immediate: true })

function time(at: number) {
  return new Date(at).toLocaleString('en-GB', { dateStyle: 'medium', timeStyle: 'medium' })
}
</script>

<template>
  <main>
    <h1>History</h1>
    <input v-model="text" type="search" placeholder="Find in SQL" aria-label="Find in SQL" />
    <p v-if="error" class="error" role="alert">{{ error }}</p>
    <p v-else-if="entries.length === 0" class="muted">
      {{ text.trim() ? 'No query matches.' : 'Queries you run appear here, without their results.' }}
    </p>
    <ol>
      <li v-for="entry in entries" :key="entry.id">
        <header>
          <strong :class="entry.outcome">{{ OUTCOMES[entry.outcome] }}</strong>
          <EnvironmentBadge v-if="entry.environment" :environment="entry.environment" />
          <span>{{ entry.connection }}</span>
          <time class="muted">{{ time(entry.at) }}</time>
          <button @click="emit('open', entry.sql)">Open in a new tab</button>
        </header>
        <pre><SafeText :text="entry.sql" /></pre>
        <p v-if="entry.error" class="error"><SafeText :text="entry.error" /></p>
      </li>
    </ol>
    <button v-if="hasMore" @click="load(entries.at(-1)?.id ?? null)">Show older</button>
  </main>
</template>

<style scoped>
main {
  max-width: 1100px;
  margin: 0 auto;
  padding: 20px;
  display: grid;
  gap: 14px;
  justify-items: start;
}

ol {
  width: 100%;
  margin: 0;
  padding: 0;
  list-style: none;
  display: grid;
  gap: 10px;
}

li {
  display: grid;
  gap: 6px;
  min-width: 0;
  padding: 10px 12px;
  border: 1px solid var(--line);
  border-radius: 8px;
  background: var(--panel);
}

header {
  display: flex;
  gap: 12px;
  align-items: center;
}

header button {
  margin-left: auto;
}

pre {
  margin: 0;
  max-height: 160px;
  overflow: auto;
  font: 13px/1.5 var(--mono);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

.succeeded {
  color: var(--good);
}

.failed {
  color: var(--danger);
}

.unknown {
  color: var(--prod);
}
</style>
