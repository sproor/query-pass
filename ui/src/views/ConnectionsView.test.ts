import { mockIPC } from '@tauri-apps/api/mocks'
import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { beforeEach, expect, test } from 'vitest'

import type { Connection } from '../api/connections'
import ConnectionsView from './ConnectionsView.vue'

function connection(id: string): Connection {
  return {
    settings: {
      id,
      name: `Connection ${id}`,
      environment: 'prod',
      host: 'db.example.com',
      port: 3306,
      user: 'app_user',
      tunnel: null,
      tls: { mode: 'off' },
      availableToAgents: false,
    },
    rights: {
      serverVersion: '8.0.46',
      serverIsReadOnly: true,
      tables: [
        {
          database: 'app_db',
          name: `table_${id}`,
          isView: true,
          definitionIsHidden: true,
          read: 'yes',
          change: 'no',
        },
      ],
    },
  }
}

let list: Connection[] = []
let calls: [string, unknown][] = []

beforeEach(() => {
  list = [connection('a'), connection('b')]
  calls = []
  mockIPC((command, args) => {
    if (command === 'list_connections') return list
    calls.push([command, args])
    if (command === 'check_connection') throw { kind: 'other', message: 'the server is gone' }
  })
})

async function view() {
  const view = mount(ConnectionsView)
  await flushPromises()
  return view
}

async function click(view: VueWrapper, text: string) {
  await view.findAll('button').find((button) => button.text() === text)!.trigger('click')
  await flushPromises()
}

test('shows the rights of the selected connection', async () => {
  const shown = await view()

  expect(shown.text()).toContain('table_a')
  expect(shown.text()).toContain('The server is read-only')
  expect(shown.text()).toContain('cannot read what this view is made of')
  await shown.findAll('.name')[1]!.trigger('click')
  expect(shown.text()).toContain('table_b')
})

test('moves a connection up', async () => {
  const shown = await view()
  await shown.find('[aria-label="Move Connection b up"]').trigger('click')
  await flushPromises()

  expect(calls).toEqual([['reorder_connections', { order: ['b', 'a'] }]])
})

test('deletes only after a second click', async () => {
  const shown = await view()
  await click(shown, 'Delete')
  expect(calls).toEqual([])

  await click(shown, 'Delete with its password')
  expect(calls).toEqual([['delete_connection', { id: 'a' }]])
})

test('shows the error of a check and keeps the old rights', async () => {
  const shown = await view()
  await click(shown, 'Check again')

  expect(shown.find('[role=alert]').text()).toBe('the server is gone')
  expect(shown.text()).toContain('table_a')
})
