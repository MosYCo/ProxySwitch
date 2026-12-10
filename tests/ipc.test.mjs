import test from 'node:test'
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import ts from 'typescript'

// Exercise the frontend wrappers with a bridge that records their IPC requests.
const bridge = `data:text/javascript;base64,${Buffer.from('export async function invoke(command, args) { return { command, args } }\nexport class Channel {}').toString('base64')}`
async function loadApi(path) {
  const source = await readFile(new URL(path, import.meta.url), 'utf8')
  const { outputText } = ts.transpileModule(source, { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext } })
  const module = outputText.replaceAll('"@tauri-apps/api/core"', JSON.stringify(bridge))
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
})

test('environment lookup sends both project and environment names', async () => {
  assert.deepEqual(await client.envApi.get('demo', 'staging'), {
    command: 'get_environment',
    args: { project: 'demo', name: 'staging' },
  })
})
