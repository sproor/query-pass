<script setup lang="ts">
import { computed, ref, watch } from 'vue'

import { activityAnswer, type Activity, type AgentOutcome } from '../api/activity'
import { asSentence, toCommandError } from '../api/connections'
import EnvironmentBadge from './EnvironmentBadge.vue'
import SafeText from './SafeText.vue'

const props = defineProps<{ entry: Activity }>()

/** More would make the window slow. The rest comes on demand. */
const SHOWN = 20_000
const OUTCOMES: Record<AgentOutcome, string> = {
  unfinished: 'Unfinished',
  answered: 'Answered',
  refused: 'Refused by the rules',
  refusedByUser: 'Refused by you',
  expired: 'No answer in time',
  cancelled: 'Cancelled',
  failed: 'Failed',
}

const isOpen = ref(false)
const answer = ref<string | null>(null)
const isLoaded = ref(false)
const isWhole = ref(false)
const error = ref('')

const asked = computed(() => {
  const { question } = props.entry
  if (question.kind === 'query') return question.sql
  const place = question.database ? `${question.database}.` : ''
  if (question.kind === 'describeTable') return `Columns of ${place}${question.table}`
  return question.database ? `Tables of ${question.database}` : 'All tables'
})
const shown = computed(() =>
  isWhole.value ? (answer.value ?? '') : (answer.value ?? '').slice(0, SHOWN),
)

async function load() {
  if (!isOpen.value || isLoaded.value) return
  try {
    answer.value = await activityAnswer(props.entry.id)
    isLoaded.value = props.entry.outcome !== 'unfinished'
    error.value = ''
  } catch (failure) {
    error.value = toCommandError(failure).message
  }
}
watch([isOpen, () => props.entry.outcome], load)

function time(at: number) {
  return new Date(at).toLocaleString('en-GB', { dateStyle: 'medium', timeStyle: 'medium' })
}
</script>

<template>
  <li :class="{ unmasked: entry.isUnmasked }">
    <header>
      <EnvironmentBadge :environment="entry.environment" />
      <strong :class="entry.outcome">{{ OUTCOMES[entry.outcome] }}</strong>
      <span class="agent">calls itself “<SafeText :text="entry.agent" is-name />”</span>
      <span v-if="entry.connection">{{ entry.connection }}</span>
      <span v-if="entry.rows !== null">{{ entry.rows }} {{ entry.rows === 1 ? 'row' : 'rows' }}</span>
      <span v-if="entry.tookMs !== null">{{ (entry.tookMs / 1000).toFixed(1) }} s</span>
      <time class="muted">{{ time(entry.at) }}</time>
      <span v-if="entry.isUnmasked" class="real">Real values</span>
      <button :aria-expanded="isOpen" @click="isOpen = !isOpen">
        {{ isOpen ? 'Hide answer' : 'Show answer' }}
      </button>
    </header>
    <pre><SafeText :text="asked" /></pre>
    <p v-if="entry.outcome === 'unfinished'" class="muted">
      The agent still waits, or the app ended before it could answer.
      <template v-if="entry.question.kind === 'query' && entry.environment === 'prod'">
        If you approved it or allowed an hour without questions, it may have run.
      </template>
    </p>
    <p v-if="entry.note" class="muted">Only for you: {{ asSentence(entry.note) }}</p>

    <template v-if="isOpen">
      <p v-if="error" class="error" role="alert">{{ error }}</p>
      <p v-if="entry.isUnmasked" class="danger">
        Masking was off, so this answer holds real personal data.
      </p>
      <p v-if="answer === null" class="muted">The agent got nothing.</p>
      <template v-else>
        <pre class="answer" aria-label="Answer"><SafeText :text="shown" /></pre>
        <button v-if="shown.length < answer.length" @click="isWhole = true">
          Show all {{ answer.length.toLocaleString('en') }} characters
        </button>
      </template>
    </template>
  </li>
</template>

<style scoped>
li {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 8px;
  justify-items: start;
  padding: 10px 12px;
  border: 1px solid var(--line);
  border-radius: 8px;
  background: var(--panel);
}

.unmasked {
  border-left: 5px solid var(--danger);
}

header {
  display: flex;
  flex-wrap: wrap;
  gap: 4px 12px;
  align-items: center;
  width: 100%;
}

header button {
  margin-left: auto;
}

.agent {
  max-width: 45ch;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

pre {
  width: 100%;
  margin: 0;
  max-height: 160px;
  overflow: auto;
  background: var(--panel);
  font: 13px/1.5 var(--mono);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

.answer {
  max-height: 320px;
  padding: 8px;
  border: 1px solid var(--line);
  border-radius: 6px;
  background: var(--soft);
}

.answered {
  color: var(--good);
}

.failed,
.danger {
  color: var(--danger);
}

.unfinished {
  color: var(--prod);
}

.real {
  padding: 1px 8px;
  border-radius: 6px;
  background: var(--danger);
  color: var(--panel);
  font-weight: 600;
}
</style>
