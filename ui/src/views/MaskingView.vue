<script setup lang="ts">
import { computed, onActivated, ref, watch } from 'vue'

import { asSentence, toCommandError } from '../api/connections'
import {
  loadMasking,
  previewMasking,
  saveMasking,
  type Coverage,
  type Kind,
  type MaskingRules,
} from '../api/masking'
import { minutes } from '../text'

defineProps<{
  /** Milliseconds until masking comes back, or `null` if it is on. */
  offFor: number | null
}>()
const emit = defineEmits<{ turnOff: []; turnOn: [] }>()

const KINDS: { kind: Kind; label: string; short: string }[] = [
  { kind: 'email', label: 'Email: shows i***@***.com', short: 'as i***@***.com' },
  { kind: 'phone', label: 'Phone: shows ***42', short: 'as ***42' },
  { kind: 'name', label: 'Name: shows I***', short: 'as I***' },
  { kind: 'address', label: 'Address, birth date: shows nothing', short: 'completely' },
  { kind: 'secret', label: 'Password, token: shows nothing', short: 'completely' },
]
/** More names than anybody reads at once. The filter finds the rest. */
const SHOWN = 200

const form = ref<MaskingRules>({ rules: [], exceptions: [] })
const saved = ref('')
const coverage = ref<Coverage | null>(null)
const exception = ref('')
const filter = ref('')
const isAsking = ref(false)
const error = ref('')
const message = ref('')

const isChanged = computed(() => saved.value !== '' && JSON.stringify(form.value) !== saved.value)
const matches = (column: string) =>
  column.toLowerCase().includes(filter.value.trim().toLowerCase())
const hidden = computed(() => coverage.value?.hidden.filter((h) => matches(h.column)) ?? [])
const excepted = computed(() => coverage.value?.excepted.filter(matches) ?? [])
const openTexts = computed(() => coverage.value?.openTexts.filter(matches) ?? [])

async function load() {
  try {
    form.value = await loadMasking()
    saved.value = JSON.stringify(form.value)
    error.value = ''
  } catch (failure) {
    error.value = toCommandError(failure).message
  }
}
void load()
// The view is kept, together with rules that are not saved yet.
onActivated(() => {
  if (saved.value === '') return
  isAsking.value = false
  void (isChanged.value ? preview() : load())
})

let asked = 0
let waiting: ReturnType<typeof setTimeout> | undefined
/** Shows what the rules would do before they are saved. */
async function preview() {
  const request = ++asked
  try {
    const found = await previewMasking(form.value)
    if (request !== asked) return
    coverage.value = found
    error.value = ''
  } catch (failure) {
    if (request === asked) error.value = toCommandError(failure).message
  }
}
watch(
  form,
  () => {
    message.value = ''
    clearTimeout(waiting)
    waiting = setTimeout(preview, 250)
  },
  { deep: true },
)

async function save() {
  // A rule can be added while the others are being saved.
  const sent = JSON.stringify(form.value)
  try {
    await saveMasking(JSON.parse(sent))
    saved.value = sent
    message.value = 'Saved. The next answer to an agent follows these rules.'
    error.value = ''
  } catch (failure) {
    error.value = toCommandError(failure).message
  }
}

function except(column: string) {
  const text = column.trim()
  if (text && !form.value.exceptions.includes(text)) form.value.exceptions.push(text)
}

function addException() {
  except(exception.value)
  exception.value = ''
}

/** An exception can also be written without a database. */
function hideAgain(column: string) {
  const short = column.split('.').slice(1).join('.')
  form.value.exceptions = form.value.exceptions.filter((e) => e !== column && e !== short)
}

function hide(column: string) {
  form.value.rules.push({ pattern: column.split('.').at(-1)!, kind: 'secret' })
}

function shownAs(kind: Kind) {
  return KINDS.find((known) => known.kind === kind)!.short
}
</script>

<template>
  <main>
    <h1>What agents see of personal data</h1>

    <section class="panel switch" :class="{ off: offFor !== null }">
      <template v-if="offFor !== null">
        <p>
          <strong>Agents see REAL values.</strong> Masking comes back by itself in
          <strong>{{ minutes(offFor) }}</strong
          >.
        </p>
        <button class="primary" @click="emit('turnOn')">Hide personal data now</button>
      </template>
      <template v-else-if="isAsking">
        <p>
          Every agent will see real names, emails and tokens for 30 minutes, and the log keeps
          them for 30 days.
        </p>
        <button class="danger" @click="(emit('turnOff'), (isAsking = false))">
          Show real values
        </button>
        <button @click="isAsking = false">Keep them hidden</button>
      </template>
      <template v-else>
        <p><strong>Personal data is hidden from agents.</strong></p>
        <button @click="isAsking = true">Show real values for 30 minutes…</button>
      </template>
    </section>

    <p v-if="error" class="error" role="alert">{{ asSentence(error) }}</p>

    <div class="columns">
      <section class="panel">
        <h2>Rules</h2>
        <p class="muted">
          A column is hidden when its name matches. <code>*</code> stands for any text. The
          strictest rule wins.
        </p>
        <ul>
          <li v-for="(rule, index) in form.rules" :key="index">
            <input v-model="rule.pattern" :aria-label="`Rule ${index + 1}`" />
            <select v-model="rule.kind" :aria-label="`Kind of rule ${index + 1}`">
              <option v-for="{ kind, label } in KINDS" :key="kind" :value="kind">
                {{ label }}
              </option>
            </select>
            <button
              :aria-label="`Remove rule ${rule.pattern}`"
              title="Remove"
              @click="form.rules.splice(index, 1)"
            >
              ×
            </button>
          </li>
        </ul>
        <button @click="form.rules.push({ pattern: '', kind: 'secret' })">Add a rule</button>

        <h2>Exceptions</h2>
        <p class="muted">Single columns that agents see although a rule matches.</p>
        <ul>
          <li v-for="(name, index) in form.exceptions" :key="name">
            <code>{{ name }}</code>
            <button
              :aria-label="`Remove exception ${name}`"
              title="Remove"
              @click="form.exceptions.splice(index, 1)"
            >
              ×
            </button>
          </li>
        </ul>
        <form @submit.prevent="addException">
          <input
            v-model="exception"
            name="exception"
            placeholder="app_db.products.name"
            aria-label="New exception"
          />
          <button type="submit">Add</button>
        </form>
      </section>

      <section class="panel">
        <h2>Your columns</h2>
        <p class="muted">
          Tables behind the connections that agents may use. Columns of a view follow what is
          behind them.
        </p>
        <input v-model="filter" type="search" placeholder="Find a column" aria-label="Find a column" />
        <template v-if="coverage">
          <h3>Hidden: {{ coverage.hiddenCount.toLocaleString('en') }}</h3>
          <ul>
            <li v-for="{ column, kind } in hidden.slice(0, SHOWN)" :key="column">
              <code>{{ column }}</code> <span class="muted">{{ shownAs(kind) }}</span>
              <button @click="except(column)">Show to agents</button>
            </li>
          </ul>
          <template v-if="coverage.excepted.length > 0">
            <h3>Shown because of an exception: {{ coverage.excepted.length }}</h3>
            <ul>
              <li v-for="column in excepted.slice(0, SHOWN)" :key="column">
                <code>{{ column }}</code>
                <button @click="hideAgain(column)">Hide again</button>
              </li>
            </ul>
          </template>
          <h3>Text that no rule hides: {{ coverage.openCount.toLocaleString('en') }}</h3>
          <p v-if="coverage.openCount > 0" class="muted">
            Look here for personal data under other names. Only email addresses in these texts are
            hidden.
          </p>
          <ul>
            <li v-for="column in openTexts.slice(0, SHOWN)" :key="column">
              <code>{{ column }}</code>
              <button @click="hide(column)">Hide</button>
            </li>
          </ul>
        </template>
      </section>
    </div>

    <div class="save">
      <button class="primary" :disabled="!isChanged" @click="save">Save</button>
      <button :disabled="!isChanged" @click="load">Discard changes</button>
      <span role="status" class="muted">
        {{ message || (isChanged ? 'Not saved yet.' : '') }}
      </span>
    </div>
  </main>
</template>

<style scoped>
main {
  max-width: 1300px;
  margin: 0 auto;
  padding: 20px;
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 14px;
}

.panel {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 10px;
  align-content: start;
  justify-items: start;
  padding: 16px;
  border: 1px solid var(--line);
  border-radius: 8px;
  background: var(--panel);
}

.switch {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  border-left: 5px solid var(--good);
}

.switch p {
  margin-right: auto;
}

.switch.off {
  border-left-color: var(--danger);
  color: var(--danger);
}

.columns {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  gap: 14px;
  align-items: start;
}

h3 {
  margin: 6px 0 0;
  font-size: 14px;
}

ul {
  width: 100%;
  max-height: 45vh;
  margin: 0;
  padding: 0;
  overflow: auto;
  list-style: none;
  display: grid;
  gap: 4px;
}

li,
form {
  display: flex;
  gap: 8px;
  align-items: center;
  width: 100%;
}

li code {
  overflow-wrap: anywhere;
}

li button {
  margin-left: auto;
}

li input {
  flex: 1;
  font-family: var(--mono);
}

li select {
  flex: 1;
}

.save {
  position: sticky;
  bottom: 0;
  display: flex;
  gap: 8px;
  align-items: center;
  padding: 10px 0;
  background: var(--page);
}
</style>
