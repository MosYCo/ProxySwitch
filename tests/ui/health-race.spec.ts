import { test, expect, type Page } from "@playwright/test"

type Mode = "stale-healthy" | "stale-unhealthy" | "stale-empty"

const pushedTime = "2026-12-15T09:30:00Z"

async function holdSecondHealthQuery(page: Page, mode: Mode) {
  await page.addInitScript((mode: string) => {
    type Internals = { invoke: (command: string, args?: Record<string, unknown>) => Promise<unknown> }
    interface Hold { snapshot: Record<string, unknown>; release?: () => void }
    let internals: Internals
    Object.defineProperty(window, "__TAURI_INTERNALS__", {
      configurable: true,
      get: () => internals,
      set: (value: Internals) => {
        const base = value.invoke
        let calls = 0
        value.invoke = async (command, args) => {
          if (command === "get_health_status") {
            calls++
            if (calls === 2) {
              const snapshot = await base(command, args) as Record<string, unknown>
              let held = structuredClone(snapshot)
              if (mode === "stale-unhealthy") {
                (held as { storefront: { development: unknown } }).storefront.development = { healthy: false, last_check: "2026-10-20T08:30:00Z", latency_ms: null, error: "stale failure" }
              } else if (mode === "stale-empty") {
                held = {}
              }
              const hold: Hold = { snapshot }
              ;(window as unknown as { __healthHold: Hold }).__healthHold = hold
              return new Promise(resolve => { hold.release = () => resolve(held) })
            }
          }
          return base(command, args)
        }
        internals = value
      },
    })
  }, mode)
  await page.goto("/tests/perf/fixture.html?logs=20&backend=optimized")
  await expect(page.getByRole("heading", { name: "项目总览", exact: true })).toBeVisible()
  await expect.poll(() => page.evaluate(() => Boolean((window as unknown as { __healthHold?: { release?: () => void } }).__healthHold?.release))).toBe(true)
  await page.getByRole("button", { name: "配置项目 storefront", exact: true }).click()
  await expect(page.getByRole("region", { name: "环境 development", exact: true })).toBeVisible()
}

async function pushHealth(page: Page, healthy: boolean) {
  await page.evaluate(({ healthy, pushedTime }) => {
    const hold = (window as unknown as { __healthHold: { snapshot: Record<string, unknown> } }).__healthHold
    const next = structuredClone(hold.snapshot) as { storefront: { development: unknown } }
    next.storefront.development = healthy
      ? { healthy: true, last_check: pushedTime, latency_ms: 5 }
      : { healthy: false, last_check: pushedTime, latency_ms: null, error: "latest pushed failure" }
    ;(window as unknown as { __perf: { emit: (event: string, payload: unknown) => void } }).__perf.emit("health-updated", next)
  }, { healthy, pushedTime })
}

async function releaseStaleQuery(page: Page) {
  await page.evaluate(() => (window as unknown as { __healthHold: { release: () => void } }).__healthHold.release())
  await page.waitForTimeout(300)
}

async function formattedTime(page: Page, value: string) {
  return page.evaluate((value) => new Date(value).toLocaleTimeString("zh-CN", { hour12: false, hour: "2-digit", minute: "2-digit", second: "2-digit" }), value)
}

test("旧 healthy 查询不能覆盖较新的 unhealthy 推送", async ({ page }) => {
  await holdSecondHealthQuery(page, "stale-healthy")
  await pushHealth(page, false)
  const current = page.getByRole("region", { name: "环境 development", exact: true })
  await expect(current.getByText("连接异常", { exact: true })).toBeVisible()
  await releaseStaleQuery(page)
  await expect(current.getByText("连接异常", { exact: true })).toBeVisible()
  await expect(current.getByText("连接正常", { exact: true })).toHaveCount(0)
  await expect(current).toContainText(await formattedTime(page, pushedTime))
})

test("旧 unhealthy 查询不能覆盖较新的 healthy 推送", async ({ page }) => {
  await holdSecondHealthQuery(page, "stale-unhealthy")
  await pushHealth(page, true)
  const current = page.getByRole("region", { name: "环境 development", exact: true })
  // Healthy rows append the latency, so match the status prefix instead of
  // requiring a text node with only "连接正常".
  await expect(current.getByText(/连接正常/)).toBeVisible()
  await releaseStaleQuery(page)
  await expect(current.getByText(/连接正常/)).toBeVisible()
  await expect(current.getByText("连接异常", { exact: true })).toHaveCount(0)
  await expect(current).toContainText(await formattedTime(page, pushedTime))
})

test("旧空结果不能覆盖较新的有效推送", async ({ page }) => {
  await holdSecondHealthQuery(page, "stale-empty")
  await pushHealth(page, false)
  const current = page.getByRole("region", { name: "环境 development", exact: true })
  await expect(current.getByText("连接异常", { exact: true })).toBeVisible()
  await releaseStaleQuery(page)
  await expect(current.getByText("连接异常", { exact: true })).toBeVisible()
  await expect(current).toContainText(await formattedTime(page, pushedTime))
})
