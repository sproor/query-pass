import { invoke } from '@tauri-apps/api/core'

export interface Card {
  id: number
  agent: string
  connection: string
  server: string
  tunnel: string | null
  database: string | null
  tables: string[]
  sql: string
  /** Masking is off, so the agent would see real values. */
  isUnmasked: boolean
  /** The query uses a column that masking hides. */
  touchesMasked: boolean
  state: 'waiting' | 'approved' | 'allowed' | 'refused' | 'expired' | 'cancelled'
  leftMs: number
}

/** `approveForAnHour` also covers everything else of the same agent on the same connection. */
export type Answer = 'refuse' | 'approve' | 'approveForAnHour'

/** An agent that may read without a question. */
export interface UnaskedAgent {
  agent: string
  connection: string
  leftMs: number
}

export function waitingApprovals(): Promise<Card[]> {
  return invoke('waiting_approvals')
}

/** `false` if the answer does not count, for example because it came too late. */
export function answerApproval(id: number, answer: Answer): Promise<boolean> {
  return invoke('answer_approval', { id, answer })
}

export function unaskedAgents(): Promise<UnaskedAgent[]> {
  return invoke('unasked_agents')
}

/** Every agent has to ask again. */
export function askAgain(): Promise<void> {
  return invoke('ask_again')
}
