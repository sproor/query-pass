import { mockIPC } from '@tauri-apps/api/mocks'
import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { beforeEach, expect, test } from 'vitest'

import type { ConnectionSettings } from '../api/connections'
import ConnectionForm from './ConnectionForm.vue'

const saved: ConnectionSettings = {
  id: 'main',
  name: 'Main',
  environment: 'prod',
  host: 'db.example.com',
  port: 3306,
  user: 'app_user',
  tunnel: null,
  tls: { mode: 'requiredWithCa', caFile: '/etc/ssl/ca.pem' },
  availableToAgents: true,
}

let calls: Record<string, unknown>[] = []
let failure: unknown = null

beforeEach(() => {
  calls = []
  failure = null
  mockIPC((_command, args) => {
    calls.push(args as Record<string, unknown>)
    if (failure) throw failure
  })
})

async function submit(form: VueWrapper) {
  await form.find('form').trigger('submit')
  await flushPromises()
}

function local(form: VueWrapper) {
  return form.find<HTMLOptionElement>('option[value=local]').element
}

test('sends a new connection with its password', async () => {
  const form = mount(ConnectionForm, { props: { settings: null } })
  await form.find('[name=name]').setValue('Sample')
  await form.find('[name=host]').setValue('localhost')
  await form.find('[name=user]').setValue('app_user')
  await form.find('[name=password]').setValue('sample-password')
  await form.find('[name=environment]').setValue('local')
  await submit(form)

  expect(calls).toEqual([
    {
      settings: {
        id: '',
        name: 'Sample',
        environment: 'local',
        host: 'localhost',
        port: 3306,
        user: 'app_user',
        tunnel: null,
        tls: { mode: 'off' },
        availableToAgents: false,
      },
      password: 'sample-password',
      withoutCheck: false,
    },
  ])
  expect(form.emitted('saved')).toHaveLength(1)
})

test('keeps the saved password when the field is empty', async () => {
  const form = mount(ConnectionForm, { props: { settings: saved } })
  expect(form.find<HTMLInputElement>('[name=password]').element.value).toBe('')
  await submit(form)

  expect(calls).toEqual([{ settings: saved, password: null, withoutCheck: false }])
})

test('offers Local only for this computer and without a tunnel', async () => {
  const form = mount(ConnectionForm, { props: { settings: null } })
  await form.find('[name=host]').setValue('db.example.com')
  expect(local(form).disabled).toBe(true)

  await form.find('[name=host]').setValue('127.0.0.1')
  expect(local(form).disabled).toBe(false)
  await form.find('[name=environment]').setValue('local')

  await form.find('[name=usesTunnel]').setValue(true)
  expect(local(form).disabled).toBe(true)
  expect(form.find<HTMLSelectElement>('[name=environment]').element.value).toBe('prod')
})

test('saves without a check only after the check has failed', async () => {
  const form = mount(ConnectionForm, { props: { settings: saved } })
  expect(form.text()).not.toContain('Save anyway')

  failure = { kind: 'checkFailed', message: 'the server did not answer in time' }
  await submit(form)
  expect(form.text()).toContain('the server did not answer in time')
  expect(form.emitted('saved')).toBeUndefined()

  failure = null
  await form.findAll('button').find((b) => b.text() === 'Save anyway')!.trigger('click')
  await flushPromises()
  expect(calls[1]).toMatchObject({ withoutCheck: true })
  expect(form.emitted('saved')).toHaveLength(1)
})

test('does not offer to save invalid settings', async () => {
  const form = mount(ConnectionForm, { props: { settings: saved } })
  failure = { kind: 'other', message: 'Local is only for a server on this computer' }
  await submit(form)

  expect(form.text()).toContain('Local is only for a server on this computer')
  expect(form.text()).not.toContain('Save anyway')
})
