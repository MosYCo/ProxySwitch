import test from 'node:test'
import assert from 'node:assert/strict'
import { loadTypeScript } from './load-typescript.mjs'

const { createRefreshCoordinator } = await loadTypeScript('../src/lib/refreshCoordinator.ts')

const task = () => {
  let calls = 0
  return { calls: () => calls, run: () => { calls++ } }
}
const noop = () => {}
const coordinatorFor = (projects, routes = noop) => createRefreshCoordinator({ projects, routes, health: noop, settings: noop, history: noop }, 0)

test('requests from one operation share a single refresh', async () => {
  const projects = task()
  const coordinator = coordinatorFor(projects.run)
  await Promise.all([coordinator.run('projects'), coordinator.run('projects'), coordinator.run('projects')])
  assert.equal(projects.calls(), 1)
  await coordinator.run('projects')
  assert.equal(projects.calls(), 2)
})

test('a request arriving during a slow refresh always gets a trailing refresh', async () => {
  let server = 'dev'
  let visible = ''
  let calls = 0
  let release
  const coordinator = coordinatorFor(() => {
    calls++
    const snapshot = server
    if (calls === 1) return new Promise(resolve => { release = () => { visible = snapshot; resolve() } })
    visible = snapshot
    return Promise.resolve()
  })
  const first = coordinator.run('projects')
  await new Promise(resolve => setTimeout(resolve, 0))
  server = 'prod'
  const final = coordinator.run('projects')
  release()
  await Promise.all([first, final])
  assert.equal(calls, 2)
  assert.equal(visible, 'prod')
})

test('rapid consecutive changes drain to the latest snapshot', async () => {
  let version = 0
  let visible = 0
  let calls = 0
  const releases = []
  const coordinator = coordinatorFor(() => {
    calls++
    const snapshot = version
    if (calls === 1) return new Promise(resolve => releases.push(() => { visible = snapshot; resolve() }))
    visible = snapshot
    return Promise.resolve()
  })
  const first = coordinator.run('projects')
  await new Promise(resolve => setTimeout(resolve, 0))
  version = 2
  const second = coordinator.run('projects')
  version = 3
  const third = coordinator.run('projects')
  releases.shift()()
  await Promise.all([first, second, third])
  assert.equal(calls, 2)
  assert.equal(visible, 3)
})

test('resources refresh independently and a slow resource does not block another', async () => {
  let projects = 0
  let routes = 0
  let release
  const coordinator = coordinatorFor(() => { projects++; return new Promise(resolve => { release = resolve }) }, () => { routes++ })
  const slow = coordinator.run('projects')
  await new Promise(resolve => setTimeout(resolve, 0))
  await coordinator.run('routes')
  release()
  await slow
  assert.equal(projects, 1)
  assert.equal(routes, 1)
})

test('a failed refresh is not cached as an in-flight success', async () => {
  let calls = 0
  const coordinator = coordinatorFor(() => { calls++; throw new Error('boom') })
  await assert.rejects(() => coordinator.run('projects'))
  await assert.rejects(() => coordinator.run('projects'))
  assert.equal(calls, 2)
})
