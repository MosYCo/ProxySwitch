import test from 'node:test'
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'

async function packageVersion(path) {
  return JSON.parse(await readFile(new URL(path, import.meta.url), 'utf8')).version
}

test('Tauri npm packages share the Rust crate minor version', async () => {
  const lock = await readFile(new URL('../src-tauri/Cargo.lock', import.meta.url), 'utf8')
  const crate = /\[\[package\]\]\s*\r?\nname = "tauri"\s*\r?\nversion = "(\d+\.\d+)\.\d+"/.exec(lock)
  assert.ok(crate, 'tauri crate version must exist in Cargo.lock')
  for (const name of ['api', 'cli']) {
    const version = await packageVersion(`../node_modules/@tauri-apps/${name}/package.json`)
    assert.equal(
      version.split('.').slice(0, 2).join('.'),
      crate[1],
      `@tauri-apps/${name} ${version} must match the tauri crate ${crate[1]}.x`,
    )
  }
})
