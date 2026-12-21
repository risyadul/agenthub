import test from 'node:test'
import assert from 'node:assert/strict'
import { sensitiveArgument, identifier } from '../src/lib/stdio.ts'

test('WARN-004 accepts benign underscore option assignments', () => {
  for (const arg of [
    '--max_old_space_size=4096',
    '--max-old-space-size=4096',
    '--http2-max-session-memory',
    '--foo_bar=abc123',
  ])
    assert.equal(sensitiveArgument(arg), false)
})
test('WARN-004 rejects opaque values, padding and credential flags', () => {
  for (const arg of [
    'abcd_EFGH_12345678901234',
    '--flag=abcd_EFGH_abcdefghijklmno',
    '--flag=abcd_EFGH_12345678901234',
    '--some_option=abcd_EFGH_12345678901234',
    'abcd_EFGH_123456789012==',
    '--abcd_EFGH_1234567890==',
    '--api_key=x',
    '--token',
    '-H',
  ])
    assert.equal(sensitiveArgument(arg), true)
})
test('IDs and binding keys are bounded ASCII identifiers', () => {
  for (const id of ['', 'a/b', 'a.b', 'é', 'a'.repeat(65)]) assert.equal(identifier.test(id), false)
  assert.ok(identifier.test('a_-1'.repeat(16)))
})

test('BLOCK-004 rejects single and double trailing padding on option-shaped tokens', () => {
  for (const arg of ['--abc2_defghijkl_mnopqs=', '--abc2_defghijkl_mnopqs=='])
    assert.ok(sensitiveArgument(arg))
  assert.equal(sensitiveArgument('--max_old_space_size=4096'), false)
})

test('R2 BLOCK-004 permits path and negative values and rejects opaque values and padding', () => {
  for (const arg of [
    '--max_old_space_size=4096',
    '--diagnostic_output_directory=/tmp',
    '--diagnostic_threshold_offset=-1',
  ])
    assert.ok(!sensitiveArgument(arg))
  for (const arg of [
    '--abc2_defghijkl_mnopqs=',
    '--abc2_defghijkl_mnopqs==',
    '--diagnostic_output_directory=abcd_EFGH_12345678901234',
    '--diagnostic_output_directory=-pfixture',
    '--diagnostic_threshold_offset=--token',
  ])
    assert.ok(sensitiveArgument(arg))
})

test('R3 BLOCK-004 checks one-word and two-component option operands', () => {
  for (const name of ['--arg', '--extra-arg', '--Extra_Arg2']) {
    for (const value of ['-pfixture', '-ufixture', '-Hfixture', 'abcd_EFGH_12345678901234'])
      assert.ok(sensitiveArgument(name + '=' + value))
    for (const value of ['/tmp', '-1']) assert.ok(!sensitiveArgument(name + '=' + value))
  }
})

test('R3 BLOCK-004 checks opaque outer names and nested credentials', () => {
  for (const arg of [
    '--abcd_EFGH_12345678901234=/tmp',
    '--arg=PWD=fixture',
    '--extra-arg=--arg=-pfixture',
  ])
    assert.ok(sensitiveArgument(arg))
})
