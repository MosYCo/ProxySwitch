import test from 'node:test'
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import ts from 'typescript'

// Exercise the frontend wrappers with a bridge that records their IPC requests.
const bridge = `data:text/javascript;base64,${Buffer.from('export async function invoke(command, args) { (globalThis.__invokes ??= []).push({ command, args }); return { command, args } }\nexport class Channel {}').toString('base64')}`
// The consent dialog is a UI concern; this test records the IPC that reaches it.
const externalWrite = `data:text/javascript;base64,${Buffer.from('export async function runExternalWrite(action) { return action() }').toString('base64')}`
async function loadApi(path) {
  const source = await readFile(new URL(path, import.meta.url), 'utf8')
  const { outputText } = ts.transpileModule(source, { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext } })
  const module = outputText
    .replaceAll('"@tauri-apps/api/core"', JSON.stringify(bridge))
    .replaceAll('"@/lib/externalWrite"', JSON.stringify(externalWrite))
  return import(`data:text/javascript;base64,${Buffer.from(module).toString('base64')}`)
}

const client = await loadApi('../src/api/client.ts')
const updater = await loadApi('../src/api/updater.ts')

test('every frontend IPC operation targets a registered Tauri command', async () => {
  const main = await readFile(new URL('../src-tauri/src/main.rs', import.meta.url), 'utf8')
  const handler = main.match(/\.invoke_handler\(tauri::generate_handler!\[([\s\S]*?)\]\)/)
  assert.ok(handler, 'Tauri command registry must exist')
  const registered = new Set([...handler[1].matchAll(/\w+::(\w+)/g)].map(match => match[1]))
  for (const [name, api] of Object.entries({ ...client, ...updater })) {
    for (const [operation, invoke] of Object.entries(api)) {
      const request = await invoke()
      assert.ok(registered.has(request.command), `${name}.${operation} invokes unregistered command ${request.command}`)
    }
  }
  // The consent helper is called from the API layer rather than an exported API object.
  assert.ok(registered.has('resolve_external_write'), 'external write confirmation must target a registered command')
})

test('project sharing sends only the requested scope, not header values or a full configuration', async () => {
  for (const project of [null, 'demo']) {
    assert.deepEqual(await client.settingsApi.exportProjects(project), { command: 'export_projects', args: { project } })
  }
})

test('external write consent resolves the preview token and retries only after confirmation', async () => {
  const { runExternalWrite, setExternalWriteHandler } = await loadApi('../src/lib/externalWrite.ts')
  const preview = { token: 'token-1', operation: '切换环境', target: 'http://127.0.0.1:2019', current_admin: 'localhost:2019', next_admin: 'localhost:2020', projects: 1 }
  const failingAction = () => {
    let first = true
    return async (token) => {
      if (first) { first = false; throw new Error(`需要确认 EXTERNAL_WRITE:${JSON.stringify(preview)}`) }
      assert.equal(token, 'token-1', 'the retry must carry the confirmed token')
      return 'saved'
    }
  }
  globalThis.__invokes = []
  setExternalWriteHandler(async () => false)
  await assert.rejects(runExternalWrite(failingAction()), /取消/)
  assert.deepEqual(globalThis.__invokes, [{ command: 'resolve_external_write', args: { token: 'token-1', confirmed: false } }])

  globalThis.__invokes = []
  setExternalWriteHandler(async candidate => { assert.deepEqual(candidate, preview); return true })
  assert.equal(await runExternalWrite(failingAction()), 'saved')
  assert.deepEqual(globalThis.__invokes, [{ command: 'resolve_external_write', args: { token: 'token-1', confirmed: true } }])
  setExternalWriteHandler(null)
})

test('environment lookup sends both project and environment names', async () => {
  assert.deepEqual(await client.envApi.get('demo', 'staging'), {
    command: 'get_environment',
    args: { project: 'demo', name: 'staging' },
  })
})
