import { mockIPC } from '@tauri-apps/api/mocks'
import { flushPromises, mount } from '@vue/test-utils'
import { beforeEach, expect, test } from 'vitest'

import type { HistoryEntry } from '../api/query'
import HistoryView from './HistoryView.vue'

function entry(id: number, changes: Partial<HistoryEntry> = {}): HistoryEntry {
  return {
    id,
    at: 1_798_000_000_000,
    connection: 'Main',
    environment: 'prod',
    sql: `SELECT ${id}`,
    outcome: 'succeeded',
    error: null,
    ...changes,
  }
}

let calls: unknown[] = []
let found: HistoryEntry[] = []
beforeEach(() => {
  calls = []
  mockIPC((_command, args) => {
    calls.push(args)
    return found
  })
})

test('shows how each query ended and opens one again', async () => {
  found = [
    entry(2, { sql: 'DELETE FROM <b>users</b>', outcome: 'unknown' }),
    entry(1, { outcome: 'failed', error: 'MySQL error 1054', environment: 'local' }),
  ]
  const view = mount(HistoryView)
  await flushPromises()

  expect(view.text()).toContain('Result unknown')
  expect(view.findAll('.badge').map((badge) => badge.text())).toEqual(['Prod', 'Local'])
  expect(view.text()).toContain('MySQL error 1054')
  expect(view.find('pre b').exists()).toBe(false)
  await view.find('li button').trigger('click')
  expect(view.emitted('open')).toEqual([['DELETE FROM <b>users</b>']])
})

test('searches and loads older entries', async () => {
  found = Array.from({ length: 100 }, (_, index) => entry(200 - index))
  const view = mount(HistoryView)
  await flushPromises()
  await view.find('input').setValue('users')
  await flushPromises()
  found = [entry(5)]
  await view.findAll('button').at(-1)!.trigger('click')
  await flushPromises()

  expect(calls).toEqual([
    { text: '', before: null },
    { text: 'users', before: null },
    { text: 'users', before: 101 },
  ])
  expect(view.findAll('li')).toHaveLength(101)
  expect(view.text()).not.toContain('Show older')
})

test('writes out characters that would turn a statement around', async () => {
  found = [entry(1, { sql: 'DELETE FROM a /*\u202e*/' })]
  const view = mount(HistoryView)
  await flushPromises()

  expect(view.find('pre').text()).toBe('DELETE FROM a /*\\u202e*/')
})
