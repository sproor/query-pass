import { mockIPC } from '@tauri-apps/api/mocks'
import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'

import type { Card } from '../api/approval'
import ApprovalWindow from './ApprovalWindow.vue'

function card(id: number, changes: Partial<Card> = {}): Card {
  return {
    id,
    agent: `agent ${id}`,
    connection: 'Main',
    server: 'app_user@db.example.com:3306',
    tunnel: 'gate.example.com',
    database: 'app_db',
    tables: ['app_db.users', 'app_db.orders'],
    sql: `SELECT ${id}`,
    isUnmasked: false,
    touchesMasked: true,
    state: 'waiting',
    leftMs: 119_400,
    ...changes,
  }
}

let cards: Card[] = []
let answers: unknown[] = []
let view: VueWrapper

beforeEach(() => {
  vi.useFakeTimers()
  cards = [card(1)]
  answers = []
  mockIPC((command, args) => {
    if (command === 'waiting_approvals') return structuredClone(cards)
    answers.push(args)
    return true
  })
})
afterEach(() => {
  view.unmount()
  vi.useRealTimers()
  vi.restoreAllMocks()
})

async function show() {
  view = mount(ApprovalWindow, { attachTo: document.body })
  await flushPromises()
}

async function pass(milliseconds: number) {
  await vi.advanceTimersByTimeAsync(milliseconds)
  await flushPromises()
}

function buttons(index = 0) {
  return view.findAll('article')[index]!.findAll('button')
}

function approve(index = 0) {
  return buttons(index)[1]!
}

function forAnHour(index = 0) {
  return buttons(index)[2]!
}

test('tells in plain words who asks for what', async () => {
  await show()
  const text = view.text()

  for (const part of [
    'An AI agent wants to read from Prod',
    'Calls itself“agent 1”',
    'Main',
    'app_user@db.example.com:3306 through gate.example.com',
    'app_db.users, app_db.orders',
    'Hidden from the agent',
    'SELECT 1',
    '2:00',
  ]) {
    expect(text).toContain(part)
  }
  expect(text).not.toContain('REAL')
})

test('warns when the agent would see real values', async () => {
  cards = [card(1, { isUnmasked: true })]
  await show()

  expect(view.text()).toContain('Masking is off: the agent will see REAL values')
})

test('the statement and the name of the agent are shown as plain text', async () => {
  cards = [card(1, { agent: '<b>nice</b>', sql: "SELECT '<img src=x>\u202e'" })]
  await show()

  expect(view.text()).toContain('<b>nice</b>')
  expect(view.text()).toContain("SELECT '<img src=x>\\u202e'")
  expect(view.find('b, img').exists()).toBe(false)
})

test('nothing can be approved in the first second, and nothing has the focus', async () => {
  await show()
  expect(document.activeElement).toBe(document.body)
  expect(approve().attributes('disabled')).toBeDefined()
  await pass(900)
  await approve().trigger('click')
  expect(answers).toEqual([])

  await pass(200)
  await approve().trigger('click')
  expect(answers).toEqual([{ id: 1, answer: 'approve' }])
})

test('refusing works at once', async () => {
  await show()
  await buttons()[0]!.trigger('click')

  expect(answers).toEqual([{ id: 1, answer: 'refuse' }])
})

test('an hour without questions needs the same care as an approval', async () => {
  cards = [card(1), card(2, { sql: `SELECT '${'a\u0430'.repeat(600)}'` })]
  await show()
  expect(forAnHour().text()).toBe('Approve and don’t ask for 1 hour')
  expect(view.text()).toContain('reads everything on Main without a question')
  expect(forAnHour().attributes('disabled')).toBeDefined()
  await pass(1100)
  // Nobody can judge the second one.
  expect(forAnHour(1).attributes('disabled')).toBeDefined()

  await forAnHour().trigger('click')
  expect(answers).toEqual([{ id: 1, answer: 'approveForAnHour' }])

  cards = [card(1, { state: 'allowed' }), card(2)]
  await pass(300)
  expect(view.findAll('article')[0]!.text()).toContain('You allowed this agent')
})

test('a long statement must be read to its end', async () => {
  const size = (name: string, value: number) =>
    vi.spyOn(HTMLElement.prototype, name as 'clientHeight', 'get').mockReturnValue(value)
  size('scrollHeight', 900)
  size('clientHeight', 200)
  cards = [card(1, { sql: 'SELECT\n'.repeat(60) + '1' })]
  await show()
  await pass(1100)
  expect(approve().attributes('disabled')).toBeDefined()
  expect(forAnHour().attributes('disabled')).toBeDefined()
  expect(view.text()).toContain('The statement has 61 lines. Scroll to its end')

  const statement = view.find('pre')
  statement.element.scrollTop = 700
  await statement.trigger('scroll')
  expect(approve().attributes('disabled')).toBeUndefined()
  // Going back to the start takes nothing away.
  statement.element.scrollTop = 0
  await statement.trigger('scroll')
  expect(approve().attributes('disabled')).toBeUndefined()
})

test('an ended question keeps its place, so no other button moves under the mouse', async () => {
  cards = [card(1), card(2), card(3)]
  await show()
  await pass(1100)
  const second = approve(1).element

  cards = [
    card(1, { state: 'cancelled' }),
    card(2),
    card(3, { state: 'expired' }),
    card(4),
  ]
  await pass(300)

  const articles = view.findAll('article')
  expect(articles.map((article) => article.find('pre').text())).toEqual([
    'SELECT 1',
    'SELECT 2',
    'SELECT 3',
    'SELECT 4',
  ])
  expect(articles[0]!.findAll('button')).toHaveLength(0)
  expect(articles[0]!.text()).toContain('The agent does not wait any more')
  expect(articles[2]!.text()).toContain('The time is over')
  expect(approve(1).element).toBe(second)
  // The new one has a first second of its own.
  expect(approve(3).attributes('disabled')).toBeDefined()
})

test('a statement that cannot be marked to its end cannot be approved', async () => {
  cards = [card(1, { sql: `SELECT '${'a\u0430'.repeat(600)}'` })]
  await show()
  await pass(1000)

  expect(approve().attributes('disabled')).toBeDefined()
  expect(buttons()[0]!.attributes('disabled')).toBeUndefined()
  expect(view.text()).toContain('It cannot be approved')
})
