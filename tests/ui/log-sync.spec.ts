import { test, expect, type Page } from "@playwright/test"

type PerfWindow = typeof window & {
  __perf: {
    reset: () => void
    counts: () => { total: number; by: Record<string, number> }
    emit: (event: string, payload: unknown) => void
    appendLog: (entry: Record<string, unknown>, deliver?: boolean) => void
    lastPageAfter: number
    logResponses: number
  }
}

async function openRuntimeLogs(page: Page) {
  await page.goto("/tests/perf/fixture.html?logs=600&backend=optimized")
  await expect(page.getByRole("heading", { name: "项目总览", exact: true })).toBeVisible()
  await page.getByRole("button", { name: "运行日志", exact: true }).click()
  await page.getByRole("tab", { name: /软件事件/ }).click()
  await expect(page.getByRole("region", { name: "软件事件", exact: true })).toBeVisible()
}

test("日志增量同步只拉取已同步水位之后的记录，虚拟列表只渲染可视区", async ({ page }) => {
  await openRuntimeLogs(page)
  const rows = await page.locator('[data-slot="scroll-area-viewport"] article').count()
  expect(rows).toBeGreaterThan(0)
  expect(rows).toBeLessThan(60)

  await page.evaluate(() => {
    const perf = (window as unknown as PerfWindow).__perf
    perf.reset()
    perf.emit("log-created", {
      id: 601,
      timestamp: "2026-10-20T09:00:00Z",
      level: "INFO",
      category: "system",
      message: "增量日志已到达",
      data: { sequence: 601 },
    })
  })
  await expect(page.getByText("增量日志已到达", { exact: true })).toBeVisible()
  const liveCalls = await page.evaluate(() => (window as unknown as PerfWindow).__perf.counts())
  expect(liveCalls.by.get_logs || 0).toBe(0)
  expect(liveCalls.by.get_logs_page || 0).toBe(0)

  const responsesBefore = await page.evaluate(() => (window as unknown as PerfWindow).__perf.logResponses)
  await page.evaluate(() => window.dispatchEvent(new Event("focus")))
  await expect.poll(() => page.evaluate(() => (window as unknown as PerfWindow).__perf.logResponses)).toBeGreaterThan(responsesBefore)
  // A live event does not prove the ids below it were delivered, so the page
  // watermark stays at the last fully synced id.
  expect(await page.evaluate(() => (window as unknown as PerfWindow).__perf.lastPageAfter)).toBe(600)
  const syncCalls = await page.evaluate(() => (window as unknown as PerfWindow).__perf.counts())
  expect(syncCalls.by.get_logs || 0).toBe(0)
  expect(syncCalls.by.get_logs_page || 0).toBe(1)
})

test("短暂丢失的实时事件会由下一次增量同步补回", async ({ page }) => {
  await openRuntimeLogs(page)
  await page.evaluate(() => {
    const perf = (window as unknown as PerfWindow).__perf
    perf.appendLog({ id: 601, timestamp: "2026-10-20T09:00:00Z", level: "INFO", category: "system", message: "离线事件 601", data: { sequence: 601 } }, false)
    perf.appendLog({ id: 602, timestamp: "2026-10-20T09:00:01Z", level: "INFO", category: "system", message: "在线事件 602", data: { sequence: 602 } }, true)
  })
  await expect(page.getByText("在线事件 602", { exact: true })).toBeVisible()
  await page.evaluate(() => window.dispatchEvent(new Event("focus")))
  // The page must start from the last synced id (600), not the highest event
  // id (602), or the missed 601 would be skipped forever.
  await expect.poll(() => page.evaluate(() => (window as unknown as PerfWindow).__perf.lastPageAfter)).toBe(600)
  await expect(page.getByText("离线事件 601", { exact: true })).toBeVisible()
  await expect(page.getByText("在线事件 602", { exact: true })).toBeVisible()
})

test("清空与待合并批次同 tick 到达时不会复活旧记录", async ({ page }) => {
  await openRuntimeLogs(page)
  await page.evaluate(() => {
    const perf = (window as unknown as PerfWindow).__perf
    perf.emit("log-created", { id: 601, timestamp: "2026-10-20T09:00:00Z", level: "INFO", category: "system", message: "应被清空的记录", data: { sequence: 601 } })
    perf.emit("logs-cleared", { source: "runtime", through_id: 601 })
  })
  await page.waitForTimeout(250)
  await expect(page.getByText("应被清空的记录", { exact: true })).toHaveCount(0)
})

test("单来源清空不推进全局同步水位，仍有未同步记录会被补取", async ({ page }) => {
  await openRuntimeLogs(page)
  await page.evaluate(() => {
    const perf = (window as unknown as PerfWindow).__perf
    perf.appendLog({ id: 601, timestamp: "2026-10-20T09:00:00Z", level: "INFO", category: "system", message: "清空后补取的事件", data: { sequence: 601 } }, false)
    // A clear result carries the buffer-wide last id; it must not make the
    // client skip ids it has never fetched.
    perf.emit("logs-cleared", { source: "caddy", through_id: 9999 })
    window.dispatchEvent(new Event("focus"))
  })
  await expect.poll(() => page.evaluate(() => (window as unknown as PerfWindow).__perf.lastPageAfter)).toBe(600)
  await expect(page.getByText("清空后补取的事件", { exact: true })).toBeVisible()
})
