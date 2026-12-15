import test from 'node:test'
import assert from 'node:assert/strict'
import { loadTypeScript } from './load-typescript.mjs'

const { getProjectState } = await loadTypeScript('../src/lib/projectState.ts')
const project = {
  name: 'demo', listen: ':8080', enabled: true, current: 'dev',
  environments: { dev: { addr: 'http://localhost:3000' }, staging: { addr: 'https://example.invalid/api' } },
}
const matched = {
  name: 'demo', listen: ':8080', enabled: true, current_env: 'dev',
  backend_addr: 'http://localhost:3000', route_status: 'matched',
}

test('disabled and offline projects do not keep a previous positive route result', () => {
  assert.equal(getProjectState({ ...project, enabled: false }, true, true, matched), 'disabled')
  assert.equal(getProjectState(project, false, true, matched), 'stopped')
})

test('an active engine and a selected environment alone do not confirm forwarding', () => {
  assert.notEqual(getProjectState(project, true), 'running')
  const unknown = getProjectState(project, true, true, { ...matched, route_status: 'unknown' })
  const unmatched = getProjectState(project, true, true, { ...matched, route_status: 'unmatched' })
  assert.notEqual(unknown, 'running')
  assert.notEqual(unmatched, 'running')
  assert.notEqual(unknown, unmatched)
  assert.equal(getProjectState(project, true, true, matched), 'running')
})

test('a route result for a different project, port, selection or backend cannot survive an edit or restore', () => {
  for (const change of [
    { name: 'another' }, { listen: ':8081' }, { current: 'staging' },
    { environments: { dev: { addr: 'http://localhost:3001' } } },
  ]) {
    assert.notEqual(getProjectState({ ...project, ...change }, true, true, matched), 'running', JSON.stringify(change))
  }
})

test('an unknown engine status is never presented as running', () => {
  assert.equal(getProjectState(project, true, false, matched), 'checking')
  assert.equal(getProjectState(project, false, false, matched), 'checking')
})

test('a project needs its own selected environment before it can serve requests', () => {
  assert.equal(getProjectState({ ...project, current: '' }, true), 'unconfigured')
  assert.equal(getProjectState({ ...project, environments: {} }, true), 'unconfigured')
  assert.equal(getProjectState({ ...project, current: 'toString' }, true), 'unconfigured')
})
