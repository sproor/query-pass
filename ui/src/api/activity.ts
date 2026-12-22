import { invoke } from '@tauri-apps/api/core'

import type { Environment } from './connections'

export type AgentOutcome =
  | 'unfinished'
  | 'answered'
  | 'refused'
  | 'refusedByUser'
  | 'expired'
  | 'cancelled'
  | 'failed'

export type Question =
  | { kind: 'query'; sql: string }
  | { kind: 'listTables'; database: string | null }
  | { kind: 'describeTable'; database: string | null; table: string }

export interface Activity {
  id: number
  at: number
  agent: string
  environment: Environment
  question: Question
  outcome: AgentOutcome
  connection: string | null
  tookMs: number | null
  rows: number | null
  /** The answer holds real values. */
  isUnmasked: boolean
  /** The agent did not get this. */
  note: string | null
}

export interface ActivityFilter {
  environment: Environment | null
  outcome: AgentOutcome | null
}

export function listActivity(filter: ActivityFilter, before: number | null): Promise<Activity[]> {
  return invoke('list_activity', { filter, before })
}

/** Exactly what the agent got, or `null` if it got nothing. */
export function activityAnswer(id: number): Promise<string | null> {
  return invoke('activity_answer', { id })
}
