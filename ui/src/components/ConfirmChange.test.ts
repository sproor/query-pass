import { mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, expect, test, vi } from 'vitest'

import type { Confirmation } from '../api/query'
import ConfirmChange from './ConfirmChange.vue'

const confirmation: Confirmation = {
  id: 1,
  target: {
    name: 'Main',
    server: 'app_user@db.example.com:3306',
    tunnel: 'gate.example.com',
    environment: 'prod',
    database: 'app_db',
    serverIsReadOnly: false,
    why: 'onlyOne',
  },
  sql: "UPDATE users SET name = '<b>x</b>'",
  reason: 'change',
  doubt: null,
  warnings: [],
}

let dialog: VueWrapper
function show(changes: Partial<Confirmation> = {}) {
  dialog = mount(ConfirmChange, {
    props: { confirmation: { ...confirmation, ...changes } },
    attachTo: document.body,
  })
  return dialog
}
afterEach(() => dialog.unmount())

test('shows the environment, the server, the login, the database and the whole statement', () => {
  const text = show().text()

  for (const part of [
    'Run this change on Prod?',
    'Main',
    'app_user@db.example.com:3306 through gate.example.com',
    'database app_db',
    confirmation.sql,
  ]) {
    expect(text).toContain(part)
  }
  expect(dialog.find('pre b').exists()).toBe(false)
})

test('warns only when Rust did', () => {
  // The text looks dangerous, but it is not for the window to judge.
  expect(show({ sql: 'DELETE FROM users' }).find('[role=alert]').exists()).toBe(false)
  dialog.unmount()

  const warned = show({ warnings: ['noWhere', 'drop'] }).find('[role=alert]')
  expect(warned.text()).toContain('There is no WHERE')
  expect(warned.text()).toContain('DROP deletes')
  dialog.unmount()

  const routine = show({ warnings: ['routine'] }).find('[role=alert]')
  expect(routine.text()).toContain('Several statements stand inside')
})

test('the Enter that has started the query does not confirm', async () => {
  show()
  const cancel = dialog.findAll('button')[0]!
  expect(cancel.text()).toBe('Cancel')
  expect(document.activeElement).toBe(cancel.element)

  const held = new KeyboardEvent('keydown', {
    key: 'Enter',
    repeat: true,
    bubbles: true,
    cancelable: true,
  })
  cancel.element.dispatchEvent(held)

  expect(held.defaultPrevented).toBe(true)
  expect(dialog.emitted()).not.toHaveProperty('confirm')
})

test('Escape cancels', async () => {
  show()
  await dialog.find('dialog').trigger('cancel')

  expect(dialog.emitted('cancel')).toHaveLength(1)
})

test('a long statement is there to its end', () => {
  const sql = `${'-- a long line\n'.repeat(5000)}DELETE FROM users`

  expect(show({ sql }).find('pre').element.textContent).toBe(sql)
})

test('explains why a read needs a confirmation', () => {
  const text = show({ reason: 'unprovenRead', doubt: 'the function touch is unknown' }).text()

  expect(text).toContain('looks like a read')
  expect(text).toContain('the function touch is unknown')
})

test('a double click cannot confirm what its first click has opened', async () => {
  vi.useFakeTimers()
  show()
  const run = dialog.findAll('button')[1]!
  await run.trigger('click')
  expect(dialog.emitted()).not.toHaveProperty('confirm')

  vi.advanceTimersByTime(500)
  await dialog.vm.$nextTick()
  await run.trigger('click')
  vi.useRealTimers()

  expect(dialog.emitted('confirm')).toHaveLength(1)
})

test('shows the statement that runs, not one that only looks like it', () => {
  const sql =
    'DELETE FROM orders WHERE user_id = 1 /*\u202e \u2066AND total < 1\u2069 \u2066small ones only */'
  const text = show({ sql }).find('pre').text()

  expect(text).toContain('/*\\u202e \\u2066AND total < 1\\u2069')
  expect(text).not.toMatch(/[\u202e\u2066\u2069]/)
})

test('a part out of sight has to be seen before it can run', async () => {
  vi.useFakeTimers()
  const size = (name: 'scrollHeight' | 'clientHeight', value: number) =>
    vi.spyOn(HTMLElement.prototype, name, 'get').mockReturnValue(value)
  size('scrollHeight', 900)
  size('clientHeight', 200)
  show({ sql: `DELETE FROM orders WHERE user_id = 1${'\n'.repeat(60)}OR 1` })
  vi.advanceTimersByTime(500)
  await dialog.vm.$nextTick()

  const run = dialog.findAll('button')[1]!
  expect(run.attributes('disabled')).toBeDefined()
  expect(dialog.text()).toContain('The statement has 61 lines. Scroll to its end')

  const statement = dialog.find('pre')
  statement.element.scrollTop = 700
  await statement.trigger('scroll')
  expect(run.attributes('disabled')).toBeUndefined()
  vi.restoreAllMocks()
  vi.useRealTimers()
})
