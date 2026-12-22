import { mockIPC } from '@tauri-apps/api/mocks'
import { flushPromises, mount } from '@vue/test-utils'
import { beforeEach, expect, test } from 'vitest'

import type { Cell } from '../api/query'
import ResultTable from './ResultTable.vue'

let calls: [string, unknown][] = []
beforeEach(() => {
  calls = []
  mockIPC((command, args) => {
    calls.push([command, args])
    if (command === 'cell_text') return 'the whole text'
  })
})

function table(rows: Cell[][], columns = ['id', 'name']) {
  return mount(ResultTable, { props: { run: 'run', columns, rows } })
}

test('draws only the rows in sight', () => {
  const columns = Array.from({ length: 50 }, (_, index) => `column_${index}`)
  const rows = Array.from({ length: 1000 }, (_, row) => columns.map((name) => `${name}_${row}`))
  const shown = table(rows, columns)

  expect(shown.findAll('.body .row').length).toBeLessThan(60)
  expect(shown.text()).toContain('column_49_0')
  expect(shown.text()).not.toContain('column_0_999')
})

test('draws other rows after scrolling', async () => {
  const shown = table(Array.from({ length: 1000 }, (_, row) => [String(row), `name_${row}`]))
  const scroller = shown.find('.scroller')
  scroller.element.scrollTop = 26 * 990
  await scroller.trigger('scroll')

  expect(shown.text()).toContain('name_999')
  expect(shown.text()).not.toContain('name_100 ')
})

test('shows everything as plain text', () => {
  const shown = table([['1', '<img src=x onerror=alert(1)>']])

  expect(shown.text()).toContain('<img src=x onerror=alert(1)>')
  expect(shown.find('img').exists()).toBe(false)
})

test('a missing value looks different from the word NULL', () => {
  const cells = table([[null, 'NULL']]).findAll('[role=gridcell]')

  expect(cells.map((cell) => cell.classes('missing'))).toEqual([true, false])
})

test('copies the selected rectangle by its place, not by its shown text', async () => {
  const shown = table([
    ['1', 'a'],
    ['2', { start: 'long', length: 1_000_000 }],
    ['3', 'c'],
  ])
  const cells = shown.findAll('[role=gridcell]')
  await cells[1]!.trigger('mousedown')
  await cells[3]!.trigger('mouseenter')
  window.dispatchEvent(new MouseEvent('mouseup'))
  await cells[5]!.trigger('mouseenter')
  await shown.find('.scroller').trigger('keydown', { key: 'c', ctrlKey: true })
  await flushPromises()

  expect(calls).toEqual([['copy_cells', { run: 'run', rows: [0, 1], columns: [1, 1] }]])
  expect(shown.text()).toContain('Copied 2 cells')
})

test('selects a whole row by its number', async () => {
  const shown = table([
    ['1', 'a'],
    ['2', 'b'],
  ])
  await shown.findAll('[role=rowheader]')[1]!.trigger('click')
  await shown.find('.scroller').trigger('keydown', { key: 'c', ctrlKey: true })

  expect(calls).toEqual([['copy_cells', { run: 'run', rows: [1, 1], columns: [0, 1] }]])
})

test('opens a cut text in full', async () => {
  const shown = table([['1', { start: 'the', length: 14 }]])
  expect(shown.text()).toContain('the…')
  await shown.findAll('[role=gridcell]')[1]!.trigger('dblclick')
  await flushPromises()

  expect(calls).toEqual([['cell_text', { run: 'run', row: 0, column: 1 }]])
  expect(shown.find('pre').text()).toBe('the whole text')
})
