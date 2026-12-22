import { mockIPC } from '@tauri-apps/api/mocks'
import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'

import type { Connection, Environment } from '../api/connections'
import type { Finished, Outcome, Prepared, Target } from '../api/query'
import QueryView from './QueryView.vue'

vi.mock('../components/SqlEditor.vue', () => import('../components/SqlEditor.fake'))

function connection(id: string, environment: Environment): Connection {
  return {
    settings: {
      id,
      name: `Connection ${id}`,
      environment,
      host: 'db.example.com',
      port: 3306,
      user: 'app_user',
      tunnel: null,
      tls: { mode: 'off' },
      availableToAgents: false,
    },
    rights: null,
  }
}

const target: Target = {
  name: 'Connection a',
  server: 'app_user@db.example.com:3306',
  tunnel: null,
  environment: 'prod',
  database: 'app_db',
  serverIsReadOnly: true,
  why: 'readOnlyServer',
}

function finished(outcome: Outcome): Finished {
  return { target, sql: 'SELECT 1', tookMs: 120, outcome }
}

function rows(count: number, hasMore = false): Outcome {
  const found = Array.from({ length: count }, (_, index) => [String(index + 1)])
  return { kind: 'rows', columns: ['id'], rows: found, hasMore, leftOut: false }
}

type Args = Record<string, unknown>
let calls: [string, Args][] = []
let answers: Record<string, (args: Args) => unknown> = {}
let view: VueWrapper

beforeEach(() => {
  calls = []
  answers = {
    load_tabs: () => ({
      tabs: [
        { title: 'Query 1', text: 'SELECT 1' },
        { title: 'Query 2', text: 'SELECT 2' },
      ],
      active: 0,
    }),
    list_connections: () => [connection('a', 'prod'), connection('b', 'local')],
    editor_structure: () => ({}),
  }
  mockIPC((command, args) => {
    calls.push([command, args as Args])
    return answers[command]?.(args as Args)
  })
})
afterEach(() => {
  view.unmount()
  vi.useRealTimers()
})

async function show() {
  view = mount(QueryView, { props: { visible: true }, attachTo: document.body })
  await flushPromises()
  return view
}

function prepared(answer: Prepared) {
  answers.prepare_query = () => answer
}

async function click(text: string) {
  const found = view.findAll('button').find((button) => button.text() === text)
  if (!found) throw new Error(`no button "${text}" in: ${view.text()}`)
  await found.trigger('click')
  await flushPromises()
}

/** The button is locked at first. */
async function runInDialog() {
  const run = view.find('dialog').findAll('button')[1]!
  await vi.waitUntil(() => !(run.element as HTMLButtonElement).disabled)
  await run.trigger('click')
  await flushPromises()
}

function sent(command: string) {
  return calls.filter(([name]) => name === command).map(([, args]) => args)
}

test('runs the text of the active tab and tells where it ran and why', async () => {
  await show()
  prepared({ kind: 'finished', result: finished(rows(2)) })
  await click('Run on Prod')

  expect(sent('prepare_query')).toMatchObject([
    {
      request: {
        text: 'SELECT 1',
        cursor: 8,
        selection: null,
        environment: 'prod',
        profile: null,
        database: null,
      },
    },
  ])
  expect(view.text()).toContain('2 rows')
  expect(view.text()).toContain('Connection a')
  expect(view.text()).toContain('app_user@db.example.com:3306, database app_db')
  expect(view.text()).toContain('its server is read-only')
})

test('the environment switch changes colour, connections and the request', async () => {
  await show()
  await view.find('select[name=profile]').setValue('a')
  expect(view.find('main').classes()).toContain('prod')

  await view.find('input[value=local]').setValue(true)
  await flushPromises()

  expect(view.find('main').classes()).toEqual(['local'])
  const picker = view.find<HTMLSelectElement>('select[name=profile]')
  expect(picker.element.value).toBe('')
  expect(picker.text()).toContain('Connection b')
  expect(picker.text()).not.toContain('Connection a')
  expect(sent('editor_structure').at(-1)).toEqual({ environment: 'local' })
  await click('Run on Local')
  expect(sent('prepare_query')).toMatchObject([
    { request: { environment: 'local', profile: null } },
  ])
})

test('starts with the environment of the first connection', async () => {
  answers.list_connections = () => [connection('b', 'local')]
  await show()

  expect(view.find('main').classes()).toEqual(['local'])
})

test('tabs are restored, added, closed and saved', async () => {
  vi.useFakeTimers()
  await show()
  expect(view.findAll('[role=tab]').map((tab) => tab.text())).toEqual(['Query 1', 'Query 2'])

  prepared({ kind: 'finished', result: finished(rows(1)) })
  await click('Run on Prod')
  await view.find('[aria-label="New query"]').trigger('click')
  await view.findAll('textarea').at(-1)!.setValue('SELECT 3')
  await view.find('[aria-label="Close Query 1"]').trigger('click')
  vi.advanceTimersByTime(300)
  await flushPromises()

  const run = (sent('prepare_query')[0]!.request as Args).run
  expect(sent('close_result')).toEqual([{ run }])
  expect(sent('save_tabs').at(-1)).toEqual({
    tabs: {
      tabs: [
        { title: 'Query 2', text: 'SELECT 2' },
        { title: 'Query 3', text: 'SELECT 3' },
      ],
      active: 1,
    },
  })
})

test('there is always one tab', async () => {
  answers.load_tabs = () => ({ tabs: [], active: 0 })
  await show()
  await view.find('[aria-label="Close Query 1"]').trigger('click')

  expect(view.findAll('[role=tab]')).toHaveLength(1)
})

test('asks for the database and repeats the same statement with it', async () => {
  await show()
  prepared({ kind: 'chooseDatabase', databases: ['app_db', 'other_db'] })
  await click('Run on Prod')
  await view.find('select[name=database]').setValue('other_db')
  await view.find('form').trigger('submit')
  await flushPromises()

  const [first, second] = sent('prepare_query').map((args) => args.request as Args)
  expect(second).toEqual({ ...first, run: second!.run, database: 'other_db' })
  // Asked again, the last answer is offered first.
  expect(view.find<HTMLSelectElement>('select[name=database]').element.value).toBe('other_db')
})

const confirm: Prepared = {
  kind: 'confirm',
  confirmation: {
    id: 7,
    target,
    sql: 'DELETE FROM users',
    reason: 'change',
    doubt: null,
    warnings: ['noWhere'],
  },
}

test('a confirmation sends its id and nothing about the statement', async () => {
  await show()
  prepared(confirm)
  await click('Run on Prod')
  expect(sent('confirm_query')).toEqual([])
  answers.confirm_query = () => finished({ kind: 'done', affected: 2, info: '' })

  await runInDialog()

  expect(sent('confirm_query')).toEqual([{ id: 7, run: expect.any(String) }])
  expect(sent('reject_query')).toEqual([])
  expect(view.text()).toContain('Rows affected: 2')
})

test('a cancelled confirmation is thrown away', async () => {
  await show()
  prepared(confirm)
  await click('Run on Prod')
  await click('Cancel')

  expect(sent('reject_query')).toEqual([{ id: 7 }])
  expect(sent('confirm_query')).toEqual([])
  expect(view.find('dialog').exists()).toBe(false)
})

test('an unknown result is shown and never repeated', async () => {
  await show()
  prepared(confirm)
  await click('Run on Prod')
  answers.confirm_query = () => finished({ kind: 'unknown', message: 'the connection was lost' })
  await runInDialog()

  expect(view.text()).toContain('Result unknown')
  expect(view.text()).toContain('The connection was lost.')
  expect(sent('confirm_query')).toHaveLength(1)
  expect(sent('prepare_query')).toHaveLength(1)
})

test('a running statement can be stopped', async () => {
  await show()
  let answer: (value: Prepared) => void = () => {}
  answers.prepare_query = () => new Promise<Prepared>((resolve) => (answer = resolve))
  await click('Run on Prod')
  expect(view.text()).toContain('Running for')
  await click('Stop')

  const run = (sent('prepare_query')[0]!.request as Args).run
  expect(sent('stop_query')).toEqual([{ run }])
  answer({ kind: 'finished', result: finished({ kind: 'stopped' }) })
  await flushPromises()
  expect(view.text()).toContain('The server has stopped the statement')
})

test('loads more rows until there are none', async () => {
  await show()
  prepared({ kind: 'finished', result: finished(rows(1000, true)) })
  await click('Run on Prod')
  expect(view.text()).toContain('First 1,000 rows')
  answers.more_rows = () => ({ rows: [['1001']], hasMore: false })
  await click('Load 1,000 more')

  expect(view.text()).toContain('1,001 rows')
  expect(view.text()).not.toContain('Load 1,000 more')
})

test('a result that was closed never looks complete', async () => {
  await show()
  prepared({ kind: 'finished', result: finished(rows(1000, true)) })
  await click('Run on Prod')
  answers.more_rows = () => {
    throw { kind: 'other', message: 'this result is closed' }
  }
  await click('Load 1,000 more')
  answers.save_csv = () => '/home/user/result.csv'
  await click('Save as CSV')

  expect(view.text()).toContain('Saved to')
  expect(view.text()).toContain('First 1,000 rows')
  expect(view.text()).not.toContain('Load 1,000 more')
})

test('says what is missing and offers to pick a connection', async () => {
  await show()
  prepared({
    kind: 'notCovered',
    missing: [
      { name: 'Connection a', serverIsReadOnly: true, needs: [] },
      { name: 'Connection c', serverIsReadOnly: false, needs: ['UPDATE on app_db.users'] },
    ],
    unchecked: ['Connection d'],
  })
  await click('Run on Prod')
  expect(view.text()).toContain('Its server is read-only')
  expect(view.text()).toContain('UPDATE on app_db.users')
  expect(view.text()).toContain('nothing is known about them: Connection d')

  prepared({ kind: 'pickProfile', reason: null })
  await click('Check Prod connections again')
  expect(sent('check_connection')).toEqual([{ id: 'a' }])
  await view.find('.choices button').trigger('click')
  await flushPromises()
  expect(sent('prepare_query').at(-1)).toMatchObject({ request: { profile: 'a' } })
})

test('a check that ends late does not repeat another statement', async () => {
  await show()
  let end: (value: unknown) => void = () => {}
  answers.check_connection = () => new Promise((resolve) => (end = resolve))
  prepared({ kind: 'unknownTables', tables: ['app_db.nwe'], unchecked: [] } as Prepared)
  await click('Run on Prod')
  await click('Check Prod connections again')
  const change = {
    id: 5,
    target,
    sql: 'UPDATE stock SET amount = amount - 1',
    reason: 'change',
    doubt: null,
    warnings: [],
  }
  prepared({ kind: 'confirm', confirmation: change } as Prepared)
  answers.confirm_query = () => new Promise(() => {})
  await click('Run on Prod')
  await runInDialog()
  const before = sent('prepare_query').length

  end({ serverVersion: '8', serverIsReadOnly: false, tables: [] })
  await flushPromises()

  expect(sent('prepare_query')).toHaveLength(before)
  expect(sent('close_result')).toHaveLength(0)
  expect(view.find('dialog').exists()).toBe(false)
})

const unknown = { kind: 'unknownTables', tables: ['new_table'], unchecked: [] } as Prepared
const which: Prepared = { kind: 'chooseDatabase', databases: ['app_db', 'other_db'] }

function requests() {
  return sent('prepare_query').map(({ request }) => {
    const { text, environment, database } = request as Args
    return [text, environment, database]
  })
}

async function type(text: string) {
  await view.find('textarea').setValue(text)
  await flushPromises()
}

test('a database chosen for one statement is never used for the next one', async () => {
  await show()
  prepared(which)
  await click('Run on Prod')
  prepared({ kind: 'finished', result: finished(rows(1)) })
  await view.find('form').trigger('submit')
  await flushPromises()

  await type('SELECT * FROM new_table')
  prepared(unknown)
  await click('Run on Prod')
  await click('Check Prod connections again')
  await view.find('.choices button').trigger('click')
  await flushPromises()

  expect(requests()).toEqual([
    ['SELECT 1', 'prod', null],
    ['SELECT 1', 'prod', 'app_db'],
    ['SELECT * FROM new_table', 'prod', null],
    ['SELECT * FROM new_table', 'prod', null],
    ['SELECT * FROM new_table', 'prod', null],
  ])
})

test('the database stays when the same statement needs a connection as well', async () => {
  await show()
  prepared(which)
  await click('Run on Prod')
  prepared(unknown)
  await view.find('form').trigger('submit')
  await flushPromises()
  await view.find('.choices button').trigger('click')
  await flushPromises()

  expect(requests().at(-1)).toEqual(['SELECT 1', 'prod', 'app_db'])
})

test('a question goes away with the statement or the place it was about', async () => {
  await show()
  for (const question of [which, unknown]) {
    for (const change of [
      () => type(`SELECT ${Math.random()}`),
      () => view.find('input[value=local]').setValue(true),
      () => view.find('select[name=profile]').setValue('a'),
    ]) {
      await view.find('input[value=prod]').setValue(true)
      await flushPromises()
      prepared(question)
      await click('Run on Prod')
      expect(view.text()).not.toContain('Results appear here')

      await change()
      await flushPromises()

      expect(view.text()).toContain('Results appear here')
    }
  }
})

test('a statement that was changed while the app looked at it gets no question', async () => {
  await show()
  let answer: (value: Prepared) => void = () => {}
  answers.prepare_query = () => new Promise<Prepared>((resolve) => (answer = resolve))
  await click('Run on Prod')
  await type('SELECT 2')
  answer(which)
  await flushPromises()

  expect(view.find('select[name=database]').exists()).toBe(false)
  expect(view.text()).toContain('was changed meanwhile')
})

test('an edit during a check of the connections stops the repetition', async () => {
  await show()
  let end: (value: unknown) => void = () => {}
  answers.check_connection = () => new Promise((resolve) => (end = resolve))
  prepared(unknown)
  await click('Run on Prod')
  await click('Check Prod connections again')
  await type('SELECT 2')
  end({ serverVersion: '8', serverIsReadOnly: false, tables: [] })
  await flushPromises()

  expect(sent('prepare_query')).toHaveLength(1)
})

test('a confirmation waits until its view is shown', async () => {
  await show()
  let answer: (value: Prepared) => void = () => {}
  answers.prepare_query = () => new Promise<Prepared>((resolve) => (answer = resolve))
  await click('Run on Prod')
  await view.setProps({ visible: false })
  answer(confirm)
  await flushPromises()
  // A modal dialog would lock the whole window, and nobody would see it.
  expect(view.find('dialog').exists()).toBe(false)

  await view.setProps({ visible: true })
  await flushPromises()

  expect(view.find('dialog').text()).toContain('DELETE FROM users')
  expect(sent('reject_query')).toEqual([])
})

test('tabs that could not be read are not replaced by an empty one', async () => {
  vi.useFakeTimers()
  answers.load_tabs = () => {
    throw { kind: 'other', message: 'the storage failed' }
  }
  await show()
  await view.find('[aria-label="New query"]').trigger('click')
  await vi.advanceTimersByTimeAsync(1000)
  expect(view.text()).toContain('the storage failed')
  expect(sent('save_tabs')).toEqual([])

  await view.findAll('textarea').at(-1)!.setValue('SELECT 3')
  await vi.advanceTimersByTimeAsync(1000)
  expect(sent('save_tabs')).toHaveLength(1)
})
