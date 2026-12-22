<script setup lang="ts">
import { onBeforeUnmount, reactive, ref, watch } from 'vue'

import { listActivity, type Activity, type ActivityFilter } from '../api/activity'
import { toCommandError } from '../api/connections'
import LogEntry from '../components/LogEntry.vue'

const PAGE = 50
const REFRESH_MS = 2000

const filter = reactive<ActivityFilter>({ environment: null, outcome: null })
const entries = ref<Activity[]>([])
const hasMore = ref(false)
const isLoaded = ref(false)
const error = ref('')
/** An answer for an older filter must not replace a newer one. */
let asked = 0

async function load(before: number | null) {
  const request = ++asked
  try {
    const found = await listActivity({ ...filter }, before)
    if (request !== asked) return
    entries.value = before === null ? found : [...entries.value, ...found]
    hasMore.value = found.length === PAGE
    isLoaded.value = true
    error.value = ''
  } catch (failure) {
    if (request === asked) error.value = toCommandError(failure).message
  }
}

watch(filter, () => load(null), { immediate: true })
// New requests appear by themselves, but not while the user reads older ones.
const clock = setInterval(() => {
  if (entries.value.length <= PAGE) void load(null)
}, REFRESH_MS)
onBeforeUnmount(() => clearInterval(clock))
</script>

<template>
  <main>
    <h1>What agents have asked</h1>
    <p class="muted">
      Every request with the exact answer the agent got. Entries are deleted after 30 days.
    </p>
    <div class="filters">
      <label>
        Environment
        <select v-model="filter.environment" name="environment">
          <option :value="null">All</option>
          <option value="prod">Prod</option>
          <option value="local">Local</option>
        </select>
      </label>
      <label>
        Outcome
        <select v-model="filter.outcome" name="outcome">
          <option :value="null">All</option>
          <option value="answered">Answered</option>
          <option value="refused">Refused by the rules</option>
          <option value="refusedByUser">Refused by you</option>
          <option value="expired">No answer in time</option>
          <option value="cancelled">Cancelled</option>
          <option value="failed">Failed</option>
          <option value="unfinished">Unfinished</option>
        </select>
      </label>
    </div>
    <p v-if="error" class="error" role="alert">{{ error }}</p>
    <p v-else-if="isLoaded && entries.length === 0" class="muted">
      {{
        filter.environment || filter.outcome ? 'Nothing matches.' : 'No agent has asked anything yet.'
      }}
    </p>
    <ol>
      <LogEntry v-for="entry in entries" :key="entry.id" :entry="entry" />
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
  grid-template-columns: minmax(0, 1fr);
  gap: 12px;
  justify-items: start;
}

ol {
  width: 100%;
  margin: 0;
  padding: 0;
  list-style: none;
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 10px;
}

.filters {
  display: flex;
  gap: 16px;
}

label {
  display: flex;
  gap: 8px;
  align-items: center;
}

select {
  width: auto;
}
</style>
