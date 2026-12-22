import { invoke } from '@tauri-apps/api/core'

export type Environment = 'prod' | 'local'

export type Tls = { mode: 'off' } | { mode: 'required' } | { mode: 'requiredWithCa'; caFile: string }

/** What the form holds, except the password. */
export interface ConnectionSettings {
  /** Empty for a new connection. */
  id: string
  name: string
  environment: Environment
  host: string
  port: number
  user: string
  tunnel: string | null
  tls: Tls
  availableToAgents: boolean
}

export type Access = 'no' | 'partly' | 'yes'

export interface TableRights {
  database: string
  name: string
  isView: boolean
  definitionIsHidden: boolean
  read: Access
  change: Access
}

export interface Rights {
  serverVersion: string
  serverIsReadOnly: boolean
  tables: TableRights[]
}

export interface Connection {
  settings: ConnectionSettings
  /** `null` if the server was never reached. */
  rights: Rights | null
}

export interface CommandError {
  kind: 'checkFailed' | 'other'
  message: string
}

/** Rust writes errors in lower case, so that they can stand inside a longer text. */
export function asSentence(text: string): string {
  const end = /[.!?]$/.test(text) ? '' : '.'
  return text.charAt(0).toUpperCase() + text.slice(1) + end
}

export function toCommandError(error: unknown): CommandError {
  if (typeof error === 'object' && error !== null && 'message' in error && 'kind' in error) {
    return error as CommandError
  }
  return { kind: 'other', message: String(error) }
}

export function listConnections(): Promise<Connection[]> {
  return invoke('list_connections')
}

/** Without a password the saved one is kept. */
export function saveConnection(
  settings: ConnectionSettings,
  password: string | null,
  withoutCheck: boolean,
): Promise<void> {
  return invoke('save_connection', { settings, password, withoutCheck })
}

export function checkConnection(id: string): Promise<Rights> {
  return invoke('check_connection', { id })
}

export function deleteConnection(id: string): Promise<void> {
  return invoke('delete_connection', { id })
}

export function reorderConnections(order: string[]): Promise<void> {
  return invoke('reorder_connections', { order })
}

export function isThisComputer(host: string): boolean {
  return ['127.0.0.1', '::1', 'localhost'].includes(host.trim())
}

/** Whether somebody on the way to the server could read or change what is sent. */
export function isOpenToOthers({ host, tunnel }: Pick<ConnectionSettings, 'host' | 'tunnel'>) {
  return tunnel === null && host.trim() !== '' && !isThisComputer(host)
}

export const EXPOSED =
  'Without encryption others on the network can read the password and all data, or answer in place of the server. Use encryption or an SSH tunnel.'
