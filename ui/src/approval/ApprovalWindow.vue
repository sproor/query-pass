<script setup lang="ts">
import { onBeforeUnmount, ref } from 'vue'

import { answerApproval, waitingApprovals, type Answer, type Card } from '../api/approval'
import { toCommandError } from '../api/connections'
import ApprovalCard from './ApprovalCard.vue'

const cards = ref<Card[]>([])
const error = ref('')

/** Asked again and again: the window has no permission to listen to events. */
async function load() {
  try {
    cards.value = await waitingApprovals()
    error.value = ''
  } catch (failure) {
    error.value = toCommandError(failure).message
  }
}

async function give(answer: Answer, card: Card) {
  try {
    const counts = await answerApproval(card.id, answer)
    if (!counts) error.value = 'This answer came too late or too early.'
  } catch (failure) {
    error.value = toCommandError(failure).message
  }
  await load()
}

void load()
const clock = setInterval(load, 300)
onBeforeUnmount(() => clearInterval(clock))
</script>

<template>
  <main>
    <p v-if="error" class="error" role="alert">{{ error }}</p>
    <ApprovalCard
      v-for="card in cards"
      :key="card.id"
      :card="card"
      @answer="give($event, card)"
    />
    <p v-if="cards.length > 1" class="muted">Closing this window refuses everything in it.</p>
  </main>
</template>

<style scoped>
main {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 12px;
  align-content: start;
  height: 100%;
  padding: 14px;
  overflow: auto;
  background: var(--page);
}
</style>
