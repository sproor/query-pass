import { invoke } from '@tauri-apps/api/core'

import type { Environment } from './connections'

export interface QueryRequest {
  /** A new id. With it the statement can be stopped. */
  run: string
  /** The whole text of the tab. Rust finds the statement in it. */
  text: string
  cursor: number
  selection: [number, number] | null
  environment: Environment
  /** `null` lets the app choose. */
  profile: string | null
  /** The answer to `chooseDatabase`. */
  database: string | null
}

export type Why =
  | 'pickedByHand'
  | 'onlyOne'
  | 'seesMoreColumns'
  | 'readOnlyServer'
  | 'firstInList'

export interface Target {
  name: string
  server: string
  tunnel: string | null
  environment: Environment
  database: string | null
  serverIsReadOnly: boolean
  why: Why
}

/** Long texts are cut. Rust keeps them whole. */
export type Cell = string | null | { start: string; length: number }

export type Outcome =
  | { kind: 'rows'; columns: string[]; rows: Cell[][]; hasMore: boolean; leftOut: boolean }
  | { kind: 'done'; affected: number; info: string }
  | { kind: 'stopped' }
  | { kind: 'unknown'; message: string }
  | { kind: 'failed'; message: string; recheck: 'changed' | 'same' | 'failed' | null }

export interface Finished {
  target: Target
  sql: string
  tookMs: number
  outcome: Outcome
}

export type Warning = 'noWhere' | 'drop' | 'truncate' | 'hiddenCode' | 'routine'

export interface Confirmation {
  id: number
  target: Target
  sql: string
  reason: 'change' | 'unprovenRead' | 'unreadable'
  doubt: string | null
  warnings: Warning[]
}

export interface Missing {
  name: string
  serverIsReadOnly: boolean
  needs: string[]
}

/** Why no connection was found, and what the user can do about it. */
export type NoConnection =
  | { kind: 'unknownTables'; tables: string[]; unchecked: string[] }
  | { kind: 'notCovered'; missing: Missing[]; unchecked: string[] }
  | { kind: 'pickProfile'; reason: string | null }

export type Prepared =
  | { kind: 'finished'; result: Finished }
  | { kind: 'confirm'; confirmation: Confirmation }
  | { kind: 'chooseDatabase'; databases: string[] }
  | { kind: 'refused'; reason: string }
  | NoConnection

/** Columns by table, tables by database. */
export type Structure = Record<string, Record<string, string[]>>

export interface EditorTabs {
  tabs: { title: string; text: string }[]
  active: number
}

export interface HistoryEntry {
  id: number
  at: number
  connection: string
  /** `null` for entries of the first versions. */
  environment: Environment | null
  sql: string
  outcome: 'succeeded' | 'failed' | 'stopped' | 'unknown'
  error: string | null
}

/** Runs a plain read. Everything else comes back with a question. */
export function prepareQuery(request: QueryRequest): Promise<Prepared> {
  return invoke('prepare_query', { request })
}

/** Runs what was shown under this id. */
export function confirmQuery(id: number, run: string): Promise<Finished> {
  return invoke('confirm_query', { id, run })
}

export function rejectQuery(id: number): Promise<void> {
  return invoke('reject_query', { id })
}

export function stopQuery(run: string): Promise<void> {
  return invoke('stop_query', { run })
}

export function closeResult(run: string): Promise<void> {
  return invoke('close_result', { run })
}

export function moreRows(run: string): Promise<{ rows: Cell[][]; hasMore: boolean }> {
  return invoke('more_rows', { run })
}

export function cellText(run: string, row: number, column: number): Promise<Cell> {
  return invoke('cell_text', { run, row, column })
}

/** Both ranges include their ends. */
export function copyCells(
  run: string,
  rows: [number, number],
  columns: [number, number],
): Promise<void> {
  return invoke('copy_cells', { run, rows, columns })
}

/** `null` if the user has closed the dialog. */
export function saveCsv(run: string): Promise<string | null> {
  return invoke('save_csv', { run })
}

export function loadTabs(): Promise<EditorTabs> {
  return invoke('load_tabs')
}

export function saveTabs(tabs: EditorTabs): Promise<void> {
  return invoke('save_tabs', { tabs })
}

export function editorStructure(environment: Environment): Promise<Structure> {
  return invoke('editor_structure', { environment })
}

export function listHistory(text: string, before: number | null): Promise<HistoryEntry[]> {
  return invoke('list_history', { text, before })
}
