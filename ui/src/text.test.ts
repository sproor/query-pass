import { expect, test } from 'vitest'

import { minutes, pieces } from './text'

/** Hidden characters in `[]`, foreign ones in `<>`. */
function marked(text: string) {
  const signs = { plain: ['', ''], hidden: ['[', ']'], foreign: ['<', '>'] }
  return pieces(text).pieces
    .map(({ text, kind }) => signs[kind][0] + text + signs[kind][1])
    .join('')
}

test('ordinary SQL stays as it is', () => {
  const sql = "SELECT *\n\tFROM `users` WHERE name = 'O''Neil' AND x <> \"y\" -- 100%"

  expect(pieces(sql).pieces).toEqual([{ text: sql, kind: 'plain' }])
  expect(pieces('a\r\nb').pieces).toEqual([{ text: 'a\nb', kind: 'plain' }])
  expect(pieces('').pieces).toEqual([])
})

test('characters that nobody sees or that turn the text around are written out', () => {
  for (const [text, shown] of [
    ['a\u202eb', 'a[\\u202e]b'],
    ['\u2066x\u2069', '[\\u2066]x[\\u2069]'],
    ['us\u200bers', 'us[\\u200b]ers'],
    ['a\u00a0b', 'a[\\u00a0]b'],
    ['a\u3000b', 'a[\\u3000]b'],
    ['a\u0000\u0007b', 'a[\\u0000\\u0007]b'],
    ['a\rb', 'a[\\u000d]b'],
    ['a\u2028b', 'a[\\u2028]b'],
    ['a\ufeffb', 'a[\\ufeff]b'],
    ['a\u00adb', 'a[\\u00ad]b'],
    ['a\u3164b', 'a[\\u3164]b'],
    ['a\ufe0fb', 'a[\\ufe0f]b'],
    ['a\u{e0041}b', 'a[\\u{e0041}]b'],
    ['a\ud800b', 'a[\\ud800]b'],
    ['a\ue000b', 'a[\\ue000]b'],
  ]) {
    expect(marked(text!)).toBe(shown)
  }
})

test('letters that can look like others are marked and stay readable', () => {
  // A Cyrillic letter in the middle of a Latin word.
  expect(marked('us\u0435rs')).toBe('us<\u0435>rs')
  expect(marked("'na\u00efve \u2602'")).toBe("'na<\u00ef>ve <\u2602>'")
  expect(marked('\u05d0\u05d1 1')).toBe('<\u05d0\u05d1> 1')
})

test('nothing is lost', () => {
  for (let start = 0; start < 0x3000; start += 0x100) {
    const codes = Array.from({ length: 0x100 }, (_, index) => String.fromCodePoint(start + index))
    const text = codes.join('')
    const back = pieces(text).pieces.map(({ text, kind }) =>
      kind === 'hidden'
        ? text.replaceAll(/\\u([0-9a-f]{4})/g, (_, hex) => String.fromCodePoint(parseInt(hex, 16)))
        : text,
    )

    expect(back.join('')).toBe(text)
  }
})

test('time is shown in minutes and seconds', () => {
  expect([120_000, 65_400, 9_001, 0, -5].map(minutes)).toEqual(['2:00', '1:06', '0:10', '0:00', '0:00'])
})

test('a name has no lines', () => {
  expect(pieces('a\nb\tc', true).pieces).toEqual([
    { text: 'a', kind: 'plain' },
    { text: '\\u000a', kind: 'hidden' },
    { text: 'b', kind: 'plain' },
    { text: '\\u0009', kind: 'hidden' },
    { text: 'c', kind: 'plain' },
  ])
})

test('a text with too much to mark stays fast, complete and safe', () => {
  const { pieces: found, isCut } = pieces('a\u0430'.repeat(80_000) + 'x\u202ey')

  expect(isCut).toBe(true)
  expect(found.length).toBeLessThan(1100)
  const shown = found.map((piece) => piece.text).join('')
  expect(shown).toBe('a\u0430'.repeat(80_000) + 'x\\u202ey')
  expect(pieces('a\u0430'.repeat(500)).isCut).toBe(false)
})
