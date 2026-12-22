import { invoke } from '@tauri-apps/api/core'

export type Kind = 'email' | 'phone' | 'name' | 'address' | 'secret'

export interface MaskingRules {
  rules: { pattern: string; kind: Kind }[]
  /** Like `app_db.users.email`. */
  exceptions: string[]
}

/** What the rules do to the real columns behind the connections that agents may use. */
export interface Coverage {
  hidden: { column: string; kind: Kind }[]
  hiddenCount: number
  excepted: string[]
  openTexts: string[]
  openCount: number
}

export function loadMasking(): Promise<MaskingRules> {
  return invoke('load_masking')
}

export function previewMasking(form: MaskingRules): Promise<Coverage> {
  return invoke('preview_masking', { form })
}

export function saveMasking(form: MaskingRules): Promise<void> {
  return invoke('save_masking', { form })
}

/** Milliseconds until masking comes back, or `null` if it is on. */
export function maskingOffFor(): Promise<number | null> {
  return invoke('masking_off_for')
}

export function turnMaskingOff(): Promise<void> {
  return invoke('turn_masking_off')
}

export function turnMaskingOn(): Promise<void> {
  return invoke('turn_masking_on')
}
