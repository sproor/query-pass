/** A part of a text from an agent, made safe for the eye. */
export interface Piece {
  text: string
  /**
   * `hidden`: a character that nobody would see, or that would turn the text around, written as
   * its number. `foreign`: characters that can look like others, such as a Cyrillic `а`.
   */
  kind: 'plain' | 'hidden' | 'foreign'
}

/**
 * Control and format characters (with everything that changes the direction of a text), unassigned
 * and private ones, separators, spaces other than the ordinary one, variation selectors, and
 * letters that have no shape. Line breaks and tabs stay as they are.
 */
const HIDDEN =
  /[\p{Cc}\p{Cf}\p{Cn}\p{Co}\p{Cs}\p{Zl}\p{Zp}\p{Zs}\u034F\u115F\u1160\u17B4\u17B5\u180B-\u180F\u2800\u3164\uFE00-\uFE0F\uFFA0\u{E0100}-\u{E01EF}]/u
const PLAIN = /^[\n\t\x20-\x7e]$/

function escaped(character: string): string {
  const code = character.codePointAt(0)!
  const hex = code.toString(16)
  return code > 0xffff ? `\\u{${hex}}` : `\\u${hex.padStart(4, '0')}`
}

/** More marks would freeze the window for a minute. */
const MAX_MARKS = 500

/** A text made safe for the eye. */
export interface SafePieces {
  pieces: Piece[]
  /**
   * There was so much unusual in the text that the rest is not marked. Hidden characters are
   * written out there as well, so nothing turns the text around.
   */
  isCut: boolean
}

/**
 * Splits a text so that everything unusual in it can be marked. Nothing is left out. A name has
 * no lines, so a line break in it is unusual as well.
 */
export function pieces(text: string, isName = false): SafePieces {
  const found: Piece[] = []
  let marks = 0
  let rest = ''
  // Line breaks of other systems would be shown as an escape in every line.
  for (const character of text.replaceAll('\r\n', '\n')) {
    const isPlain = PLAIN.test(character) && !(isName && character < ' ')
    const kind = isPlain ? 'plain' : HIDDEN.test(character) ? 'hidden' : 'foreign'
    const part = kind === 'hidden' ? escaped(character) : character
    const last = found.at(-1)
    if (marks > MAX_MARKS) rest += part
    else if (last?.kind === kind) last.text += part
    else if (kind !== 'plain' && ++marks > MAX_MARKS) rest += part
    else found.push({ text: part, kind })
  }
  const isCut = marks > MAX_MARKS
  if (isCut) found.push({ text: rest, kind: 'plain' })
  return { pieces: found, isCut }
}

/** `1:05` */
export function minutes(milliseconds: number): string {
  const seconds = Math.max(0, Math.ceil(milliseconds / 1000))
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`
}
