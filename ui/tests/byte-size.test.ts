import { expect, test } from 'vitest'
import { parseByteLimit } from '../src/byte-size'

test.each([
  ['300 megabytes', '300000000'],
  ['1 gigabyte', '1000000000'],
  ['0.5 GiB', '536870912'],
  ['1.25mebibytes', '1310720'],
  ['0.001 KB', '1'],
  [' 64 MiB ', '67108864'],
  ['18446744073709551615 bytes', '18446744073709551615'],
  ['9007199254740993', '9007199254740993'],
])('parses %s to exact bytes', (value, bytes) => {
  expect(parseByteLimit(value, 'Source byte limit')).toBe(bytes)
})
test.each(['', '-1 GB', '0', '0.1 bytes', '1e9', '300 unknown', '18446744073709551616'])(
  'rejects invalid size %s',
  (value) => expect(() => parseByteLimit(value, 'Source byte limit')).toThrow('Source byte limit'),
)
