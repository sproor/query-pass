<script setup lang="ts">
import type { Target, Why } from '../api/query'
import EnvironmentBadge from './EnvironmentBadge.vue'

defineProps<{ target: Target }>()

const WHY: Record<Why, string> = {
  pickedByHand: 'You picked this connection.',
  onlyOne: 'Chosen as the only one with the rights for this.',
  seesMoreColumns: 'Chosen because the others see only some of the columns.',
  readOnlyServer: 'Chosen because its server is read-only.',
  firstInList: 'Chosen as the first in your list of those that fit.',
}
</script>

<template>
  <span class="target">
    <EnvironmentBadge :environment="target.environment" />
    <strong>{{ target.name }}</strong>
    <span class="muted">
      {{ target.server }}<template v-if="target.tunnel"> through {{ target.tunnel }}</template>
      <template v-if="target.database">, database {{ target.database }}</template
      >.
      {{ WHY[target.why] }}
    </span>
  </span>
</template>

<style scoped>
.target {
  display: inline-flex;
  flex-wrap: wrap;
  gap: 4px 8px;
  align-items: baseline;
}
</style>
