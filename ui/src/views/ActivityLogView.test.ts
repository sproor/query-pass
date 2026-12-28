import { mockIPC } from '@tauri-apps/api/mocks'
import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, beforeEach, expect, test } from 'vitest'

import type { Activity } from '../api/activity'
import ActivityLogView from './ActivityLogView.vue'

function entry(id: number, changes: Partial<Activity> = {}): Activity {
  return {
    id,
    at: 1_798_000_000_000,
    agent: 'sample agent',
    environment: 'prod',
    question: { kind: 'query', sql: `SELECT ${id}` },
    outcome: 'answered',
    connection: 'Main',
    tookMs: 1234,
    rows: 2,
    isUnmasked: false,
    note: null,
    ...changes,
  }
}

let found: Activity[] = []
let answer: string | null = null
let calls: [string, unknown][] = []
let view: VueWrapper

beforeEach(() => {
  calls = []
  mockIPC((command, args) => {
    calls.push([command, args])
    return command === 'activity_answer' ? answer : found
  })
})
afterEach(() => view.unmount())

async function show() {
  view = mount(ActivityLogView)
  await flushPromises()
}

test('shows the question and the exact answer as plain text', async () => {
  found = [entry(1, { question: { kind: 'query', sql: "SELECT '<b>x</b>\u202e'" } })]
  answer = '{"rows":[["<img src=x onerror=alert(1)>"]]}'
  await show()
  expect(view.text()).toContain("SELECT '<b>x</b>\\u202e'")
  expect(calls.some(([command]) => command === 'activity_answer')).toBe(false)

  await view.find('li button').trigger('click')
  await flushPromises()

  expect(view.find('.answer').text()).toBe(answer)
  expect(view.find('li b, li img').exists()).toBe(false)
})

test('marks answers with real values and unfinished entries', async () => {
  found = [
    entry(2, { isUnmasked: true }),
    entry(1, { outcome: 'unfinished', connection: null, tookMs: null, rows: null }),
  ]
  found.push({ ...found[1]!, id: 0, environment: 'local' })
  await show()
  const [real, unfinished, local] = view.findAll('li')

  expect(real!.classes()).toContain('unmasked')
  expect(real!.text()).toContain('Real values')
  expect(unfinished!.text()).toContain('Unfinished')
  expect(unfinished!.text()).not.toContain('Real values')
  expect(unfinished!.text()).toContain('If you approved it or allowed an hour')
  expect(local!.text()).not.toContain('approved')
})

test('shows what only the user may know', async () => {
  found = [entry(1, { outcome: 'failed', note: 'the server did not react' })]
  await show()

  expect(view.text()).toContain('Only for you: The server did not react.')
})

test('filters and loads older entries', async () => {
  found = Array.from({ length: 50 }, (_, index) => entry(100 - index))
  await show()
  await view.find('select[name=outcome]').setValue('expired')
  await flushPromises()
  found = [entry(3)]
  await view.findAll('button').at(-1)!.trigger('click')
  await flushPromises()

  expect(calls.map(([, args]) => args)).toEqual([
    { filter: { environment: null, outcome: null }, before: null },
    { filter: { environment: null, outcome: 'expired' }, before: null },
    { filter: { environment: null, outcome: 'expired' }, before: 51 },
  ])
  expect(view.findAll('li')).toHaveLength(51)
})

test('a very long answer is not drawn at once', async () => {
  found = [entry(1)]
  answer = 'x'.repeat(1_000_000)
  await show()
  await view.find('li button').trigger('click')
  await flushPromises()
  expect(view.find('.answer').text()).toHaveLength(20_000)

  await view.findAll('li button').at(-1)!.trigger('click')
  expect(view.find('.answer').text()).toHaveLength(1_000_000)
})
