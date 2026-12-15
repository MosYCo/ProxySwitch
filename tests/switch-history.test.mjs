import test from 'node:test'
import assert from 'node:assert/strict'
import { loadTypeScript } from './load-typescript.mjs'

const { protectedSwitchPreview } = await loadTypeScript('../src/lib/protectedSwitch.ts')
const { previousSwitch } = await loadTypeScript('../src/lib/switchHistory.ts')

const project = {
  name: 'storefront',
  current: 'production',
  environments: {
    development: { addr: 'http://127.0.0.1:3000', desc: '' },
    production: { addr: 'https://api.example.com', desc: '', protected: true },
  },
}

test('protected switch markers carry the exact backend shown for confirmation', () => {
  const preview = { project: 'storefront', environment: 'production', from: 'development', to: 'production', addr: 'https://api.example.com' }
  const error = new Error(`需要确认: PROTECTED_SWITCH:${JSON.stringify(preview)}`)
  assert.deepEqual(protectedSwitchPreview(error), preview)
  assert.equal(protectedSwitchPreview(new Error('EXTERNAL_WRITE:{"token":"x"}')), null)
  assert.equal(protectedSwitchPreview(new Error('PROTECTED_SWITCH:{not json')), null)
  assert.equal(protectedSwitchPreview(new Error('PROTECTED_SWITCH:{"project":"x"}')), null)
})

test('only the latest record that still targets the current environment can be rolled back', () => {
  const records = [
    { project: 'other', from: 'a', to: 'production', at: '2026-12-15T08:00:00Z', result: 'applied' },
    { project: 'storefront', from: 'production', to: 'development', at: '2026-12-15T08:01:00Z', result: 'applied' },
    { project: 'storefront', from: 'development', to: 'production', at: '2026-12-15T08:02:00Z', result: 'saved' },
    { project: 'storefront', from: 'staging', to: 'production', at: '2026-12-15T08:03:00Z', result: 'applied' },
  ]
  assert.equal(previousSwitch(project, records).from, 'development')
  assert.equal(
    previousSwitch({ ...project, current: 'staging' }, records),
    undefined,
  )
  assert.equal(
    previousSwitch(project, [{ ...records[2], from: 'removed' }]),
    undefined,
  )
  assert.equal(
    previousSwitch(project, [{ ...records[2], from: '' }]),
    undefined,
  )
})
