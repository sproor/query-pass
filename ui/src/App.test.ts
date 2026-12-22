import { mockIPC } from '@tauri-apps/api/mocks'
import { flushPromises, mount } from '@vue/test-utils'
import { expect, test } from 'vitest'

import App from './App.vue'

test('explains what to do when there is no connection yet', async () => {
  mockIPC(() => [])

  const app = mount(App)
  await flushPromises()

  expect(app.text()).toContain('Add your first MySQL connection')
})
