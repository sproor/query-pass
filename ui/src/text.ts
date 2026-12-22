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

/**
 * Splits a text so that everything unusual in it can be marked. Nothing is left out. A name has
 * no lines, so a line break in it is unusual as well.
 */
export function pieces(text: string, isName = false): Piece[] {
  const found: Piece[] = []
  const add = (part: string, kind: Piece['kind']) => {
    const last = found.at(-1)
    if (last?.kind === kind) last.text += part
    else found.push({ text: part, kind })
  }
  // Line breaks of other systems would be shown as an escape in every line.
  for (const character of text.replaceAll('\r\n', '\n')) {
    if (PLAIN.test(character) && !(isName && character < ' ')) add(character, 'plain')
    else if (HIDDEN.test(character)) add(escaped(character), 'hidden')
    else add(character, 'foreign')
  }
  return found
}

/** `1:05` */
export function minutes(milliseconds: number): string {
  const seconds = Math.max(0, Math.ceil(milliseconds / 1000))
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`
}
