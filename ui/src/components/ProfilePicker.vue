<script setup lang="ts">
import { computed } from 'vue'

import type { Connection, Environment } from '../api/connections'

const props = defineProps<{ connections: Connection[]; environment: Environment }>()
/** The id of a connection, or an empty text for Auto. */
const profile = defineModel<string>({ required: true })

const offered = computed(() =>
  props.connections.filter((c) => c.settings.environment === props.environment),
)
</script>

<template>
  <label>
    Connection
    <select v-model="profile" name="profile">
      <option value="">Auto: the app finds one that fits</option>
      <option v-for="{ settings } in offered" :key="settings.id" :value="settings.id">
        {{ settings.name }}
      </option>
    </select>
  </label>
</template>

<style scoped>
label {
  display: flex;
  gap: 8px;
  align-items: center;
}

select {
  width: auto;
  max-width: 320px;
}
</style>
