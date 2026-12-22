<script setup lang="ts">
import { ref } from 'vue'

const props = defineProps<{
  databases: string[]
  /** The last answer in this tab, offered first. */
  last: string | null
}>()
const emit = defineEmits<{ choose: [database: string] }>()

const known = props.last !== null && props.databases.includes(props.last)
const chosen = ref(known ? props.last! : (props.databases[0] ?? ''))
</script>

<template>
  <form @submit.prevent="emit('choose', chosen)">
    <h2>Which database?</h2>
    <p>
      A name in this statement has no database in front of it, and the app does not guess. Nothing
      has run yet.
    </p>
    <div class="row">
      <select v-model="chosen" name="database" aria-label="Database">
        <option v-for="database in databases" :key="database">{{ database }}</option>
      </select>
      <button class="primary" type="submit">Use this database</button>
    </div>
    <p class="muted">Write <code>database.table</code> and the app will not ask.</p>
  </form>
</template>

<style scoped>
form {
  display: grid;
  gap: 10px;
}

.row {
  display: flex;
  gap: 8px;
}

select {
  width: auto;
  min-width: 200px;
}
</style>
