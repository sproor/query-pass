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
  state: 'waiting' | 'approved' | 'refused' | 'expired' | 'cancelled'
  leftMs: number
}

export function waitingApprovals(): Promise<Card[]> {
  return invoke('waiting_approvals')
}

/** `false` if the answer does not count, for example because it came too late. */
export function answerApproval(id: number, approve: boolean): Promise<boolean> {
  return invoke('answer_approval', { id, approve })
}
