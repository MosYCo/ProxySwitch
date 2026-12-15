#!/usr/bin/env node
// Repeatable performance baseline for the log pipeline and the switch refresh path.
// Usage: node scripts/measure-perf.mjs --label before [--backend legacy|optimized] [--only node|browser]
import { mkdir, writeFile } from "node:fs/promises"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import { createServer } from "vite"
import { chromium } from "@playwright/test"
import { loadTypeScript } from "../tests/load-typescript.mjs"

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..")
const args = process.argv.slice(2)
const option = (name, fallback) => {
  const index = args.indexOf(`--${name}`)
  return index >= 0 ? args[index + 1] : fallback
}
const label = option("label", "run")
const backend = option("backend", "legacy")
const only = option("only", "all")
const sizes = [500, 10000]
const runs = 3
const rounds = 15

const {
  initialLogState, logStateReducer, proxyRequest, filterRequests, filterLogs, groupLogs, formatLogText,
} = await loadTypeScript("../src/lib/logPresentation.ts")
const { syntheticLogs } = await loadTypeScript("../tests/perf/syntheticLogs.ts")

const median = values => {
  const sorted = [...values].sort((a, b) => a - b)
  return sorted[Math.floor(sorted.length / 2)]
}
const time = fn => {
  const start = performance.now()
  const result = fn()
  return [performance.now() - start, result]
}
const measure = (fn) => {
  const samples = []
  for (let index = 0; index < rounds; index++) samples.push(time(fn)[0])
  return Number(median(samples).toFixed(3))
}

function nodeBenchmarks() {
  const results = {}
  for (const count of sizes) {
    const entries = syntheticLogs(count)
    const configured = logStateReducer(initialLogState, { type: "configure", limit: count })
    const snapshot = measure(() => logStateReducer(configured, { type: "merge", entries }))
    const state = logStateReducer(configured, { type: "merge", entries })
    const live = { ...entries[entries.length - 1], id: count + 1, message: "live entry" }
    const append = measure(() => logStateReducer(state, { type: "merge", entries: [live] }))
    const requests = measure(() => filterRequests(entries.map(proxyRequest).filter(request => request !== null), null, "", false))
    const systemEntries = entries.filter(entry => entry.category !== "caddy")
    const filterGroup = measure(() => groupLogs(filterLogs(systemEntries, "runtime", "后端", "all", false), true))
    const requestSearch = measure(() => filterRequests(entries.map(proxyRequest).filter(request => request !== null), null, "orders", true))
    const copyText = measure(() => entries.map(formatLogText).join("\n\n"))
    results[count] = {
      snapshotMergeMs: Number(snapshot.toFixed(3)),
      appendMergeMs: append,
      requestBuildFilterMs: requests,
      requestSearchMs: requestSearch,
      logFilterGroupMs: filterGroup,
      copyTextMs: copyText,
      stateEntries: state.entries.length,
    }
  }
  return results
}

async function settle(page) {
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))))
}

async function timed(page, action, wait) {
  await page.evaluate(() => { window.__perfMark = performance.now() })
  await action()
  if (wait) await wait()
  await settle(page)
  return Number((await page.evaluate(() => performance.now() - window.__perfMark)).toFixed(1))
}

async function browserBenchmarks(baseUrl) {
  const browser = await chromium.launch()
  const results = { chromium: browser.version(), viewport: "1440x1000", sizes: {} }
  try {
    const context = await browser.newContext({ viewport: { width: 1440, height: 1000 }, reducedMotion: "reduce" })
    const page = await context.newPage()
    const errors = []
    page.on("pageerror", error => errors.push(error.message))

    const open = async count => {
      await page.goto(`${baseUrl}/tests/perf/fixture.html?logs=${count}&backend=${backend}`)
      await page.getByRole("heading", { name: "项目总览", exact: true }).waitFor()
      await page.getByRole("button", { name: "配置项目 storefront", exact: true }).waitFor()
    }

    // Warm up the Vite transform pipeline before recording.
    await open(500)

    for (const count of sizes) {
      const runsForSize = []
      for (let run = 0; run < runs; run++) {
        await open(count)
        const initial = await timed(page, () => page.getByRole("button", { name: "运行日志", exact: true }).click(), () => page.locator("article").first().waitFor())
        const requestRows = await page.locator('[data-slot="scroll-area-viewport"] article').count()
        const filter = await timed(page, () => page.getByRole("textbox", { name: "搜索请求记录", exact: true }).fill("orders"))
        const runtimeTab = await timed(page, () => page.getByRole("tab", { name: /软件事件/ }).click(), () => page.getByRole("region", { name: "软件事件", exact: true }).waitFor())
        const runtimeRows = await page.locator('[data-slot="scroll-area-viewport"] article').count()
        await page.evaluate(() => window.__perf.reset())
        const responses = await page.evaluate(() => window.__perf.logResponses)
        const focus = await timed(page, () => page.evaluate(() => window.dispatchEvent(new Event("focus"))), () => page.waitForFunction(before => window.__perf.logResponses > before, responses))
        const focusCalls = await page.evaluate(() => window.__perf.counts())
        const logCalls = Object.fromEntries(Object.entries(focusCalls.by).filter(([command]) => command.startsWith("get_logs")))
        runsForSize.push({ initial, filter, runtimeTab, requestRows, runtimeRows, focus, focusCalls: logCalls })
      }
      const pick = key => median(runsForSize.map(run => run[key]))
      results.sizes[count] = {
        initialRenderMs: pick("initial"),
        requestFilterMs: pick("filter"),
        runtimeTabMs: pick("runtimeTab"),
        requestRows: runsForSize[0].requestRows,
        runtimeRows: runsForSize[0].runtimeRows,
        focusRefreshMs: pick("focus"),
        focusCommands: runsForSize[0].focusCalls,
      }
    }

    // A switch is measured from a clean page so only the switch path is counted.
    const switchRuns = []
    for (let run = 0; run < runs; run++) {
      await open(500)
      await page.getByRole("button", { name: "配置项目 storefront", exact: true }).click()
      await page.getByRole("region", { name: "当前项目", exact: true }).waitFor()
      const staging = page.getByRole("region", { name: "环境 staging", exact: true })
      await staging.waitFor()
      await page.evaluate(() => window.__perf.reset())
      const start = Date.now()
      await staging.getByRole("button", { name: "切换到此环境", exact: true }).click()
      await page.getByText(/环境已切换|环境已选择/).first().waitFor()
      await page.waitForTimeout(400)
      switchRuns.push({ elapsedMs: Date.now() - start, commands: await page.evaluate(() => window.__perf.counts()) })
    }
    results.switch = {
      runs: switchRuns,
      commands: switchRuns[0].commands.by,
      commandCount: switchRuns[0].commands.total,
    }
    results.pageErrors = errors
    await context.close()
  } finally {
    await browser.close()
  }
  return results
}

let browserResults = null
if (only !== "node") {
  const server = await createServer({ root, logLevel: "error", server: { host: "127.0.0.1", port: 0, strictPort: false } })
  await server.listen()
  try {
    const address = server.httpServer.address()
    const port = typeof address === "object" && address ? address.port : 13042
    browserResults = await browserBenchmarks(`http://127.0.0.1:${port}`)
  } finally {
    await server.close()
  }
}

const output = {
  label,
  measuredAt: new Date().toISOString(),
  environment: {
    node: process.version,
    platform: `${process.platform} ${process.arch}`,
    chromium: browserResults?.chromium ?? null,
    viewport: browserResults?.viewport ?? null,
    backendMode: backend,
    data: "50% http.log.access.proxy entries / 50% system events, ids 1..N",
    notes: "Synthetic in-process IPC; not a real Tauri IPC or wall-clock network latency.",
  },
  nodeBenchmarks: only === "browser" ? null : nodeBenchmarks(),
  browser: browserResults,
}
const file = resolve(root, "artifacts/perf", `${label}.json`)
await mkdir(dirname(file), { recursive: true })
await writeFile(file, `${JSON.stringify(output, null, 2)}\n`)
console.log(JSON.stringify(output, null, 2))
console.log(`\n已写入 ${file}`)
