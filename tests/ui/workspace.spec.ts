import { test as base, expect, type Page } from "@playwright/test"
import { readFileSync } from "node:fs"
import type { Environment, Project } from "../../src/api/types"
import { defaultSettings } from "../../src/lib/settings"

type PreviewWindow = typeof window & {
  __TAURI_INTERNALS__: { invoke: (command: string, args?: Record<string, unknown>) => Promise<unknown> }
}

const test = base.extend<{ runtimeErrors: void }>({
  runtimeErrors: [async ({ page }, use) => {
    const errors: string[] = []
    page.on("pageerror", error => errors.push(error.message))
    await use()
    expect(errors, "页面交互期间不应出现未捕获异常").toEqual([])
  }, { auto: true }],
})

async function openProject(page: Page) {
  await page.getByRole("button", { name: "配置项目 storefront", exact: true }).click()
  await expect(page.getByRole("region", { name: "当前项目", exact: true })).toBeVisible()
}

async function enableSampleEdits(page: Page) {
  await page.evaluate(async () => {
    const api = (window as PreviewWindow).__TAURI_INTERNALS__
    const read = api.invoke
    const projects = await read("list_projects") as Project[]
    api.invoke = async (command, args = {}) => {
      if (command === "list_projects") return structuredClone(projects)
      if (command === "create_project") { projects.push(structuredClone(args.project as Project)); return args.project }
      if (command === "update_project") { Object.assign(projects.find(project => project.name === args.name)!, structuredClone(args.project as Project)); return args.project }
      if (command === "create_environment" || command === "update_environment") {
        projects.find(project => project.name === args.project)!.environments[args.name as string] = structuredClone(args.env as Environment)
        return null
      }
      return read(command, args)
    }
  })
}

test.beforeEach(async ({ page }) => {
  await page.goto("/docs/preview.html")
  await expect(page.getByRole("heading", { name: "项目总览", exact: true })).toBeVisible()
  await expect(page.getByRole("button", { name: "配置项目 storefront", exact: true })).toBeVisible()
})

test("真实应用入口经路由加载工作台并支持重新加载", async ({ page }) => {
  // Reuse sample IPC data while mounting App (including BrowserRouter) at /.
  const preview = readFileSync("docs/preview.html", "utf8")
  const mockStart = preview.indexOf("const environment =")
  const mockEnd = preview.indexOf("createRoot(document.getElementById")
  expect(mockStart).toBeGreaterThan(0)
  expect(mockEnd).toBeGreaterThan(mockStart)
  await page.addInitScript({ content: `const defaultSettings = ${JSON.stringify(defaultSettings)};\n${preview.slice(mockStart, mockEnd)}` })
  await page.goto("/")
  await expect(page.getByRole("heading", { name: "项目总览", exact: true })).toBeVisible()
  await openProject(page)
  await page.reload()
  await expect(page.getByRole("heading", { name: "项目总览", exact: true })).toBeVisible()
})

test("项目导航、键盘筛选与搜索使用官方组件", async ({ page }) => {
  await page.screenshot({ path: test.info().outputPath("overview.png"), fullPage: true, animations: "disabled" })
  await openProject(page)
  await expect(page.getByRole("region", { name: "环境 staging", exact: true })).toBeVisible()
  const all = page.getByRole("radio", { name: /全部环境/ })
  await all.focus()
  await all.press("ArrowRight")
  const selected = page.getByRole("radio", { name: /当前选择/ })
  await expect(selected).toBeFocused()
  await selected.press("Space")
  await expect(selected).toBeChecked()
  await expect(page.getByRole("region", { name: "环境 staging", exact: true })).toHaveCount(0)
  await all.click()
  await page.getByRole("textbox", { name: "搜索环境或地址", exact: true }).fill("missing-environment")
  await expect(page.getByText("没有找到匹配的环境", { exact: true })).toBeVisible()
  await page.getByRole("button", { name: "清除环境搜索", exact: true }).click()
  await expect(page.getByRole("region", { name: "环境 staging", exact: true })).toBeVisible()
  await page.screenshot({ path: test.info().outputPath("project.png"), fullPage: true })
})

test("设置标签页保留编辑内容、数字边界与放弃确认", async ({ page }) => {
  await page.getByRole("button", { name: "设置", exact: true }).click()
  const dialog = page.getByRole("dialog", { name: "设置", exact: true })
  const startup = dialog.getByRole("tab", { name: "启动与退出", exact: true })
  await startup.focus()
  await startup.press("ArrowRight")
  await expect(dialog.getByRole("tab", { name: "请求与日志", exact: true })).toHaveAttribute("aria-selected", "true")
  const capacity = dialog.getByRole("spinbutton", { name: "每个来源的缓存条数", exact: true })
  await expect(capacity).toBeVisible()
  await page.screenshot({ path: test.info().outputPath("settings.png"), fullPage: true, animations: "disabled" })
  await capacity.fill("100")
  await expect(dialog.getByRole("button", { name: "减少每个来源的缓存条数", exact: true })).toBeDisabled()
  await dialog.getByRole("button", { name: "增加每个来源的缓存条数", exact: true }).click()
  await expect(capacity).toHaveValue("101")
  await capacity.fill("10000")
  await expect(dialog.getByRole("button", { name: "增加每个来源的缓存条数", exact: true })).toBeDisabled()
  await capacity.fill("4321")
  await dialog.getByRole("tab", { name: "代理默认值", exact: true }).click()
  await dialog.getByLabel("自定义 Host", { exact: true }).fill("global.example.com")
  await dialog.getByRole("tab", { name: "Caddy 引擎", exact: true }).click()
  await dialog.getByRole("tab", { name: "代理默认值", exact: true }).click()
  await expect(dialog.getByLabel("自定义 Host", { exact: true })).toHaveValue("global.example.com")
  await dialog.getByRole("tab", { name: "请求与日志", exact: true }).click()
  await expect(capacity).toHaveValue("4321")
  expect(await dialog.locator('input:not([type="checkbox"]):not([type="hidden"]), textarea').evaluateAll(elements => elements.every(element => element.getAttribute("autocomplete") === "off"))).toBe(true)
  await dialog.getByRole("button", { name: "关闭", exact: true }).click()
  const confirmation = page.getByRole("alertdialog")
  await expect(confirmation.getByText("放弃未保存的修改？", { exact: true })).toBeVisible()
  await confirmation.getByRole("button", { name: "继续编辑", exact: true }).click()
  await expect(capacity).toHaveValue("4321")
  await dialog.getByRole("button", { name: "关闭", exact: true }).click()
  await page.getByRole("alertdialog").getByRole("button", { name: "放弃修改", exact: true }).click()
  await expect(dialog).toHaveCount(0)
})

test("分享导出仅发送项目范围，并提示重新填写敏感 Header 与检查继承值", async ({ page }) => {
  await page.evaluate(() => {
    const api = (window as PreviewWindow).__TAURI_INTERNALS__
    const read = api.invoke
    api.invoke = async (command, args) => {
      if (command === "export_projects") return `示例下载/${args?.project === null ? "all" : args?.project}.json`
      return read(command, args)
    }
  })
  await page.getByRole("button", { name: "设置", exact: true }).click()
  const dialog = page.getByRole("dialog", { name: "设置", exact: true })
  await dialog.getByRole("tab", { name: "数据与备份", exact: true }).click()
  const exportButton = dialog.getByRole("button", { name: "导出到下载目录", exact: true })
  await exportButton.click()
  await expect(dialog).toContainText("示例下载/all.json")
  await dialog.getByRole("combobox", { name: "导出项目范围", exact: true }).click()
  await page.getByRole("option", { name: "storefront", exact: true }).click()
  await exportButton.click()
  await expect(dialog).toContainText("示例下载/storefront.json")
  const data = dialog.getByRole("tabpanel", { name: "数据与备份", exact: true })
  await expect(data).toContainText(/敏感.*Header|Header.*敏感/)
  await expect(data).toContainText(/重新填写|重新配置|补填/)
  await expect(data).toContainText("继承")
})

test("高级参数折叠后仍保留值，菜单支持键盘并恢复焦点", async ({ page }) => {
  await openProject(page)
  const menu = page.getByRole("button", { name: "打开环境 staging 的更多操作", exact: true })
  await menu.click()
  await page.keyboard.press("Escape")
  await expect(menu).toBeFocused()
  await page.getByRole("button", { name: "编辑项目", exact: true }).click()
  const dialog = page.getByRole("dialog").filter({ has: page.getByText("高级代理规则", { exact: true }) })
  const trigger = dialog.getByRole("button", { name: "高级代理规则", exact: true })
  await trigger.focus()
  await trigger.press("Enter")
  const host = dialog.getByLabel("自定义 Host", { exact: true })
  await host.fill("backend.example.com")
  await trigger.click()
  await expect(host).toBeHidden()
  await trigger.click()
  await expect(host).toHaveValue("backend.example.com")
  const save = dialog.getByRole("button", { name: "保存修改", exact: true })
  await save.scrollIntoViewIfNeeded()
  const bounds = await dialog.boundingBox()
  expect(bounds?.y).toBeGreaterThanOrEqual(0)
  expect(bounds!.y + bounds!.height).toBeLessThanOrEqual(page.viewportSize()!.height)
  await expect(save).toBeInViewport()
})

test("请求筛选、日志标签页和原始详情可操作", async ({ page }) => {
  await page.getByRole("button", { name: "运行日志", exact: true }).click()
  await expect(page.getByRole("tab", { name: /请求记录/ })).toHaveAttribute("aria-selected", "true")
  await page.getByRole("button", { name: "仅看异常", exact: true }).click()
  await expect(page.getByRole("region", { name: "项目请求记录", exact: true }).getByText("1 条 · 1 条异常", { exact: false })).toBeVisible()
  await page.getByRole("button", { name: "请求详情与原始日志", exact: true }).click()
  await expect(page.getByText("请求来源：127.0.0.1", { exact: true })).toBeVisible()
  await page.getByRole("button", { name: "仅看异常", exact: true }).click()
  await page.getByRole("combobox", { name: "按项目筛选请求", exact: true }).click()
  await page.getByRole("option", { name: "storefront", exact: true }).click()
  await expect(page.getByRole("region", { name: "项目请求记录", exact: true }).getByText("3 条 · 0 条异常", { exact: false })).toBeVisible()
  await page.screenshot({ path: test.info().outputPath("requests.png"), fullPage: true })
  await page.getByRole("tab", { name: /软件事件/ }).click()
  await expect(page.getByRole("region", { name: "软件事件", exact: true })).toBeVisible()
  await page.getByRole("tab", { name: /Caddy 运行日志/ }).click()
  await expect(page.getByRole("region", { name: "Caddy 运行日志", exact: true })).toBeVisible()
})

test("主题菜单切换到暗色，官方通知跟随应用主题", async ({ page }) => {
  await page.getByRole("button", { name: "切换主题", exact: true }).click()
  await page.getByRole("menuitem", { name: "暗黑", exact: true }).click()
  await expect(page.locator("html")).toHaveClass(/dark/)
  await expect.poll(() => page.evaluate(() => localStorage.getItem("backswitch.theme"))).toBe("dark")
  const foreground = await page.getByRole("heading", { name: "项目总览", exact: true }).evaluate(element => getComputedStyle(element).color)
  await expect(page.getByRole("button", { name: "配置项目 storefront", exact: true })).toHaveCSS("color", foreground)
  await page.getByRole("button", { name: "重启", exact: true }).click()
  const toast = page.locator("[data-sonner-toast]").filter({ hasText: "服务操作失败" })
  await expect(toast).toContainText("示例预览不执行配置修改或系统操作")
  await expect(page.locator("[data-sonner-toaster]")).toHaveAttribute("data-sonner-theme", "dark")
  await page.screenshot({ path: test.info().outputPath("overview-dark.png"), fullPage: true, animations: "disabled" })
  await page.getByRole("button", { name: "Close toast", exact: true }).click()
  await expect(toast).toHaveCount(0)
  await page.reload()
  await expect(page.locator("html")).toHaveClass(/dark/)
})

test("移动端使用官方侧栏抽屉，选择项目后关闭", async ({ page }) => {
  await page.setViewportSize({ width: 600, height: 850 })
  await page.getByRole("button", { name: "切换导航", exact: true }).click()
  await page.getByRole("button", { name: "配置项目 storefront", exact: true }).click()
  await expect(page.getByRole("region", { name: "当前项目", exact: true })).toBeVisible()
  await expect(page.getByRole("dialog", { name: "Sidebar", exact: true })).toHaveCount(0)
  await page.screenshot({ path: test.info().outputPath("project-mobile.png"), fullPage: true, animations: "disabled" })
})

test("桌面导航收起后仍可打开项目，并记住布局与支持快捷键", async ({ page }) => {
  const main = page.getByRole("main")
  const before = await main.boundingBox()
  await page.getByRole("button", { name: "收起导航", exact: true }).click()
  const toggle = page.getByRole("button", { name: "切换导航", exact: true })
  await expect(toggle).toHaveAttribute("aria-expanded", "false")
  await expect.poll(async () => (await main.boundingBox())!.x).toBeLessThan(before!.x)
  expect((await main.boundingBox())!.x).toBeGreaterThan(0)
  await expect(page.getByRole("textbox", { name: "搜索项目", exact: true })).toHaveCount(0)
  const project = page.getByRole("button", { name: "配置项目 storefront", exact: true })
  await project.hover()
  await expect(page.getByRole("tooltip", { name: /storefront/ })).toBeVisible()
  await project.click()
  await expect(page.getByRole("region", { name: "当前项目", exact: true })).toBeVisible()
  await page.screenshot({ path: test.info().outputPath("sidebar-collapsed.png"), fullPage: true, animations: "disabled" })
  await page.reload()
  await expect(page.getByRole("button", { name: "展开导航", exact: true })).toBeVisible()
  await expect(toggle).toHaveAttribute("aria-expanded", "false")
  await page.keyboard.press("ControlOrMeta+b")
  await expect(toggle).toHaveAttribute("aria-expanded", "true")
  await expect(page.getByRole("textbox", { name: "搜索项目", exact: true })).toBeVisible()
})

test("环境明确区分正在转发、未使用与停止后的待生效状态", async ({ page }) => {
  await openProject(page)
  const current = page.getByRole("region", { name: "环境 development", exact: true })
  const other = page.getByRole("region", { name: "环境 staging", exact: true })
  await expect(current.getByText("正在使用 · 当前转发", { exact: true })).toBeVisible()
  await expect(current.getByRole("status", { name: "环境使用状态", exact: true })).toHaveText("正在使用")
  await expect(other.getByText("未使用", { exact: true })).toBeVisible()
  await expect(other.getByRole("button", { name: "切换到此环境", exact: true })).toBeEnabled()
  await page.getByRole("button", { name: "切换主题", exact: true }).click()
  await page.getByRole("menuitem", { name: "暗黑", exact: true }).click()
  await expect(page.locator("html")).toHaveClass(/dark/)
  await page.screenshot({ path: test.info().outputPath("environment-dark.png"), fullPage: true, animations: "disabled" })
  await page.evaluate(() => {
    const api = (window as PreviewWindow).__TAURI_INTERNALS__
    const read = api.invoke
    api.invoke = async (command, args) => command === "get_caddy_status" ? { running: false, managed: false, reachable: false, pid: 0, uptime_secs: 0 } : command === "force_health_check" ? null : read(command, args)
  })
  await page.getByRole("button", { name: "刷新工作台", exact: true }).click()
  await expect(current.getByText("正在使用 · 当前转发", { exact: true })).toHaveCount(0)
  await expect(current.getByRole("status", { name: "环境使用状态", exact: true })).toHaveText("已选择 · 待生效")
  await expect(current.getByText("启动引擎后生效", { exact: true })).toBeVisible()
  await expect(other.getByRole("button", { name: "启动引擎后切换", exact: true })).toBeDisabled()
  await page.evaluate(() => {
    const api = (window as PreviewWindow).__TAURI_INTERNALS__
    const read = api.invoke
    api.invoke = async (command, args) => {
      if (command === "get_caddy_status") return { running: true, managed: true, reachable: true, pid: 1234, uptime_secs: 1 }
      const result = await read(command, args)
      if (command === "list_projects") (result as Project[]).find(project => project.name === "storefront")!.enabled = false
      return result
    }
  })
  await page.getByRole("button", { name: "刷新工作台", exact: true }).click()
  await expect(current.getByText("启用项目后生效", { exact: true })).toBeVisible()
  await expect(current.getByText("正在使用 · 当前转发", { exact: true })).toHaveCount(0)
})

for (const scenario of [
  { name: "托管进程仍在但管理接口失联", managed: true, expected: /未确认|无法确认/ },
  { name: "外部管理接口在线但没有匹配路由", managed: false, expected: /未生效|未匹配/ },
]) {
  test(`${scenario.name}时，健康的后端也不代表正在转发`, async ({ page }) => {
    const overview = page.getByRole("region", { name: "所有项目" })
    await expect(overview.getByText("代理运行中", { exact: true })).toHaveCount(2)
    await page.evaluate(managed => {
      const api = (window as PreviewWindow).__TAURI_INTERNALS__
      const read = api.invoke
      api.invoke = async (command, args) => {
        if (command === "get_caddy_status") return { managed, running: managed, reachable: !managed, pid: managed ? 1234 : 0, uptime_secs: 0 }
        if (command === "get_proxy_status") {
          if (managed) throw new Error("模拟管理接口失联")
          return (await read(command) as object[]).map(row => ({ ...row, route_status: "unmatched" }))
        }
        if (command === "force_health_check") return null
        return read(command, args)
      }
    }, scenario.managed)
    await page.getByRole("button", { name: "刷新工作台", exact: true }).click()
    await expect(overview.getByText("代理运行中", { exact: true })).toHaveCount(0)
    await expect(overview).toContainText(scenario.expected)
    await expect(page.getByRole("region", { name: "代理概览" }).getByText(/^:?8080$/)).toHaveCount(0)
    await openProject(page)
    await expect(page.getByRole("region", { name: "当前项目", exact: true })).toContainText(scenario.expected)
    const current = page.getByRole("region", { name: "环境 development", exact: true })
    await expect(current).toContainText("连接正常")
    await expect(current).not.toContainText("当前转发")
    await expect(current).toContainText(scenario.expected)
  })
}

test("外部路由匹配时，后端连接异常与当前转发分别展示", async ({ page }) => {
  await page.evaluate(() => {
    const api = (window as PreviewWindow).__TAURI_INTERNALS__
    const read = api.invoke
    api.invoke = async (command, args) => {
      if (command === "get_caddy_status") return { managed: false, running: false, reachable: true, pid: 0, uptime_secs: 0 }
      if (command === "get_proxy_status") return (await read(command) as object[]).map(row => ({ ...row, route_status: "matched" }))
      if (command === "get_health_status") return { storefront: { development: { healthy: false, error: "模拟后端超时", last_check: "2026-10-20T08:30:00Z" } } }
      if (command === "force_health_check") return null
      return read(command, args)
    }
  })
  await page.getByRole("button", { name: "刷新工作台", exact: true }).click()
  await openProject(page)
  const current = page.getByRole("region", { name: "环境 development", exact: true })
  await expect(current.getByText("连接异常", { exact: true })).toBeVisible()
  await expect(current).toContainText("当前转发")
})

test("环境切换后不能用上一次的路由确认结果或成功提示冒充生效", async ({ page }) => {
  await openProject(page)
  await page.evaluate(async () => {
    const api = (window as PreviewWindow).__TAURI_INTERNALS__
    const read = api.invoke
    const projects = await read("list_projects") as Project[]
    const previous = (await read("get_proxy_status") as object[]).map(row => ({ ...row, route_status: "matched" }))
    api.invoke = async (command, args = {}) => {
      if (command === "get_proxy_status") return structuredClone(previous)
      if (command === "list_projects") return structuredClone(projects)
      if (command === "switch_environment") {
        const project = projects.find(project => project.name === args.project)!
        const from = project.current
        project.current = args.environment as string
        return { project: args.project, from, to: args.environment, applied: true }
      }
      return read(command, args)
    }
  })
  const staging = page.getByRole("region", { name: "环境 staging", exact: true })
  await staging.getByRole("button", { name: "切换到此环境", exact: true }).click()
  await expect(staging.getByRole("status", { name: "环境使用状态" })).toBeVisible()
  await expect(staging).not.toContainText("当前转发")
  await expect(page.getByText(/请求现已转发至 staging/)).toHaveCount(0)
})

test("外部写入确认绑定本次操作：取消不重试，确认后仅重试一次", async ({ page }) => {
  await openProject(page)
  const install = (token: string) => page.evaluate(token => {
    const api = (window as PreviewWindow).__TAURI_INTERNALS__
    const read = api.invoke
    const calls: string[] = []
    ;(window as unknown as { __writeCalls: string[] }).__writeCalls = calls
    let attempts = 0
    api.invoke = async (command, args = {}) => {
      if (command === "switch_environment") calls.push(args.externalWriteToken ? "switch_environment:confirmed" : command)
      if (command === "resolve_external_write") calls.push(`${command}:${String(args.confirmed)}`)
      if (command === "switch_environment") {
        attempts++
        if (attempts === 1) throw `EXTERNAL_WRITE:${JSON.stringify({ token, operation: "切换环境", target: "http://127.0.0.1:2019", current_admin: "localhost:2019", next_admin: "localhost:2019", projects: 2 })}`
        return { project: args.project, from: "development", to: args.environment, applied: true }
      }
      if (command === "resolve_external_write") return null
      return read(command, args)
    }
  }, token)
  const calls = () => page.evaluate(() => (window as unknown as { __writeCalls: string[] }).__writeCalls)
  const staging = page.getByRole("region", { name: "环境 staging", exact: true })

  await install("token-cancel")
  await staging.getByRole("button", { name: "切换到此环境", exact: true }).click()
  const dialog = page.getByRole("alertdialog", { name: "写入外部 Caddy？" })
  await expect(dialog).toContainText("切换环境")
  await expect(dialog).toContainText("2 个已启用项目")
  await dialog.getByRole("button", { name: "取消", exact: true }).click()
  await expect(page.getByText(/已取消对外部 Caddy 的写入/).first()).toBeVisible()
  await expect.poll(calls).toEqual(["switch_environment", "resolve_external_write:false"])

  await install("token-confirm")
  await staging.getByRole("button", { name: "切换到此环境", exact: true }).click()
  await expect(dialog).toBeVisible()
  await dialog.getByRole("button", { name: "确认写入", exact: true }).click()
  await expect.poll(calls).toEqual(["switch_environment", "resolve_external_write:true", "switch_environment:confirmed"])
})

test("受保护环境必须确认目标地址，取消不切换且历史可切回", async ({ page }) => {
  await openProject(page)
  const development = page.getByRole("region", { name: "环境 development", exact: true })
  const production = page.getByRole("region", { name: "环境 production", exact: true })
  await expect(development.getByRole("status", { name: "环境使用状态" })).toBeVisible()
  await expect(production).toContainText("受保护")

  await production.getByRole("button", { name: "确认后切换", exact: true }).click()
  const dialog = page.getByRole("alertdialog", { name: "切换到受保护环境？" })
  await expect(dialog).toContainText("storefront")
  await expect(dialog).toContainText("development → production")
  await expect(dialog).toContainText("https://api.example.com")
  await dialog.getByRole("button", { name: "取消", exact: true }).click()
  await expect(dialog).toBeHidden()
  // Cancelling performs no switch: production is still inactive.
  await expect(production.getByRole("button", { name: "确认后切换", exact: true })).toBeVisible()
  await expect(development.getByRole("status", { name: "环境使用状态" })).toBeVisible()

  await production.getByRole("button", { name: "确认后切换", exact: true }).click()
  await dialog.getByRole("button", { name: "确认切换", exact: true }).click()
  await expect(production.getByRole("status", { name: "环境使用状态" })).toBeVisible()
  const history = page.getByRole("region", { name: "切换历史" })
  await expect(history).toContainText("development")
  await expect(history).toContainText("production")
  await expect(history).toContainText("已应用")

  await history.getByRole("button", { name: "切回 development", exact: true }).click()
  await expect(development.getByRole("status", { name: "环境使用状态" })).toBeVisible()
  await expect(production.getByRole("button", { name: "确认后切换", exact: true })).toBeVisible()
})

test("较旧的路由轮询结果不能把失联的管理接口重新显示为正在转发", async ({ page }) => {
  await page.addInitScript(() => {
    type Internals = { invoke: (command: string, args?: Record<string, unknown>) => Promise<unknown> }
    let internals: Internals
    Object.defineProperty(window, "__TAURI_INTERNALS__", {
      configurable: true,
      get: () => internals,
      set: (value: Internals) => {
        const base = value.invoke
        let caddyCalls = 0
        let statusCalls = 0
        value.invoke = async (command, args) => {
          if (command === "get_caddy_status") {
            return caddyCalls++ === 0
              ? { running: false, managed: true, reachable: true, pid: 1234, uptime_secs: 1 }
              : { running: true, managed: true, reachable: false, pid: 1234, uptime_secs: 1 }
          }
          if (command === "get_proxy_status") {
            if (statusCalls++ === 0) await new Promise(resolve => setTimeout(resolve, 700))
            return ((await base(command, args)) as object[]).map(row => ({ ...row, route_status: "matched" }))
          }
          return base(command, args)
        }
        internals = value
      },
    })
  })
  await page.goto("/docs/preview.html")
  await page.getByRole("button", { name: "刷新工作台", exact: true }).click()
  const overview = page.getByRole("region", { name: "所有项目" })
  await expect(overview.getByText("代理运行中", { exact: true })).toHaveCount(0)
  await expect(overview).toContainText(/未确认|无法确认/)
  // The slower, older "matched" round arrives last and must be discarded.
  await page.waitForTimeout(900)
  await expect(overview.getByText("代理运行中", { exact: true })).toHaveCount(0)
  await expect(page.getByRole("region", { name: "代理概览" }).getByText(/^:?8080$/)).toHaveCount(0)
})

test("刷新等待期间旧路由结果立即失效，不继续显示当前转发", async ({ page }) => {
  await openProject(page)
  const current = page.getByRole("region", { name: "环境 development", exact: true })
  await expect(current).toContainText("当前转发")
  await page.evaluate(() => {
    const api = (window as PreviewWindow).__TAURI_INTERNALS__
    const read = api.invoke
    let statusCalls = 0
    api.invoke = async (command, args = {}) => {
      if (command === "get_caddy_status") return { running: true, managed: true, reachable: true, pid: 1234, uptime_secs: 1 }
      if (command === "get_proxy_status") {
        statusCalls++
        if (statusCalls > 0) await new Promise(resolve => setTimeout(resolve, 900))
        return ((await read(command, args)) as object[]).map(row => ({ ...row, route_status: "unmatched" }))
      }
      if (command === "force_health_check") return null
      return read(command, args)
    }
  })
  await page.getByRole("button", { name: "刷新工作台", exact: true }).click()
  // While the new route result is still in flight, the old confirmation is gone.
  await expect(page.getByRole("region", { name: "当前项目" }).getByText("代理运行中", { exact: true })).toHaveCount(0, { timeout: 400 })
  await expect(current).not.toContainText("当前转发", { timeout: 400 })
  await page.waitForTimeout(1100)
  await expect(current).toContainText("配置未生效")
})

test("切换期间的慢项目快照不会覆盖新选择", async ({ page }) => {
  await page.addInitScript(() => {
    type Internals = { invoke: (command: string, args?: Record<string, unknown>) => Promise<unknown> }
    let internals: Internals
    Object.defineProperty(window, "__TAURI_INTERNALS__", {
      configurable: true,
      get: () => internals,
      set: (value: Internals) => {
        const base = value.invoke
        let calls = 0
        value.invoke = async (command, args) => {
          if (command === "list_projects") {
            calls++
            ;(window as unknown as { __projectCalls: number }).__projectCalls = calls
            if (calls === 2) {
              const snapshot = await base(command, args)
              ;(window as unknown as { __slowStarted: boolean }).__slowStarted = true
              return new Promise(resolve => {
                ;(window as unknown as { __releaseSlow: () => void }).__releaseSlow = () => resolve(snapshot)
              })
            }
          }
          return base(command, args)
        }
        internals = value
      },
    })
  })
  await page.goto("/docs/preview.html")
  await expect(page.getByRole("heading", { name: "项目总览", exact: true })).toBeVisible()
  await expect.poll(() => page.evaluate(() => Boolean((window as unknown as { __slowStarted?: boolean }).__slowStarted))).toBe(true)

  await openProject(page)
  const staging = page.getByRole("region", { name: "环境 staging", exact: true })
  await staging.getByRole("button", { name: "切换到此环境", exact: true }).click()
  await expect(page.getByText("环境已切换", { exact: true }).first()).toBeVisible()
  await page.evaluate(() => (window as unknown as { __releaseSlow: () => void }).__releaseSlow())

  // The slow snapshot predates the switch; a trailing refresh must replace it.
  await expect(staging.getByRole("status", { name: "环境使用状态" })).toBeVisible()
  await expect(page.getByRole("region", { name: "环境 development", exact: true }).getByRole("status", { name: "环境使用状态" })).toHaveCount(0)
  await expect.poll(() => page.evaluate(() => (window as unknown as { __projectCalls?: number }).__projectCalls ?? 0)).toBeGreaterThanOrEqual(3)
})

test("创建和编辑项目可保存图标并在侧栏与项目页展示", async ({ page }) => {
  await enableSampleEdits(page)
  await openProject(page)
  await page.getByRole("button", { name: "编辑项目", exact: true }).click()
  const edit = page.getByRole("dialog", { name: "编辑项目", exact: true })
  const picker = edit.getByRole("button", { name: "选择项目图标", exact: true })
  await picker.click()
  const popup = page.getByRole("dialog", { name: "选择项目图标", exact: true })
  await popup.getByRole("textbox", { name: "搜索图标", exact: true }).fill("购物")
  await popup.getByRole("button", { name: "选择图标：购物袋", exact: true }).click()
  await expect(picker).toBeFocused()
  await edit.getByRole("button", { name: "保存修改", exact: true }).click()
  await expect(edit).toHaveCount(0)
  await expect(page.getByRole("button", { name: "配置项目 storefront", exact: true }).locator('[data-entity-icon="shopping-bag"]')).toBeVisible()
  await expect(page.getByRole("region", { name: "当前项目", exact: true }).locator('[data-entity-icon="shopping-bag"]')).toBeVisible()
  await page.getByRole("button", { name: "编辑项目", exact: true }).click()
  await expect(picker).toContainText("购物袋")
  await edit.getByRole("button", { name: "取消", exact: true }).click()
  await page.getByRole("button", { name: "项目总览", exact: true }).click()
  await page.getByRole("main").getByRole("button", { name: "新建项目", exact: true }).click()
  const create = page.getByRole("dialog", { name: "添加项目", exact: true })
  await create.getByLabel("项目名称", { exact: true }).fill("icon-demo")
  await create.getByLabel("监听端口", { exact: true }).fill("9191")
  await create.getByRole("button", { name: "选择项目图标", exact: true }).click()
  await page.getByRole("dialog", { name: "选择项目图标", exact: true }).getByRole("button", { name: "选择图标：火箭", exact: true }).click()
  await create.getByRole("button", { name: "创建项目", exact: true }).click()
  await expect(create).toHaveCount(0)
  await expect(page.getByRole("button", { name: "配置项目 icon-demo", exact: true }).locator('[data-entity-icon="rocket"]')).toBeVisible()
})

test("环境可创建图标、自定义组合 Emoji，并恢复自动图标", async ({ page }) => {
  await enableSampleEdits(page)
  await openProject(page)
  const card = page.getByRole("region", { name: "环境 staging", exact: true })
  await card.getByRole("button", { name: "打开环境 staging 的更多操作", exact: true }).click()
  await page.getByRole("menuitem", { name: "编辑环境", exact: true }).click()
  const edit = page.getByRole("dialog", { name: "编辑环境", exact: true })
  const picker = edit.getByRole("button", { name: "选择环境图标", exact: true })
  await picker.click()
  const popup = page.getByRole("dialog", { name: "选择环境图标", exact: true })
  await popup.getByRole("tab", { name: "Emoji", exact: true }).click()
  await popup.getByLabel("自定义 Emoji", { exact: true }).fill("🚀🌱")
  await expect(popup.getByRole("button", { name: "使用", exact: true })).toBeDisabled()
  await popup.getByLabel("自定义 Emoji", { exact: true }).fill("👩🏽‍💻")
  await page.screenshot({ path: test.info().outputPath("icon-picker.png"), fullPage: true, animations: "disabled" })
  await popup.getByRole("button", { name: "使用", exact: true }).click()
  await edit.getByRole("button", { name: "保存修改", exact: true }).click()
  await expect(card.locator('[data-entity-icon="emoji:👩🏽‍💻"]')).toBeVisible()
  await card.getByRole("button", { name: "打开环境 staging 的更多操作", exact: true }).click()
  await page.getByRole("menuitem", { name: "编辑环境", exact: true }).click()
  await expect(picker).toContainText("👩🏽‍💻")
  await picker.click()
  await popup.getByRole("button", { name: "恢复自动图标", exact: true }).click()
  await edit.getByRole("button", { name: "保存修改", exact: true }).click()
  await expect(card.locator('[data-entity-icon="flask"]')).toBeVisible()
  await page.getByRole("button", { name: "添加环境", exact: true }).click()
  const create = page.getByRole("dialog", { name: "添加环境", exact: true })
  await create.getByLabel("环境名称", { exact: true }).fill("preview")
  await create.getByLabel("后端地址", { exact: true }).fill("http://127.0.0.1:8088")
  await create.getByRole("button", { name: "选择环境图标", exact: true }).click()
  await popup.getByRole("button", { name: "选择图标：云端", exact: true }).click()
  await create.getByRole("button", { name: "添加环境", exact: true }).click()
  await expect(create).toHaveCount(0)
  await expect(page.getByRole("region", { name: "环境 preview", exact: true }).locator('[data-entity-icon="cloud"]')).toBeVisible()
})

test("较小窗口仍可滚动填写高级环境配置并访问保存按钮", async ({ page }) => {
  await page.setViewportSize({ width: 1000, height: 640 })
  await openProject(page)
  await page.getByRole("button", { name: "打开环境 staging 的更多操作", exact: true }).click()
  await page.getByRole("menuitem", { name: "编辑环境", exact: true }).click()
  const dialog = page.getByRole("dialog", { name: "编辑环境", exact: true })
  await dialog.getByRole("button", { name: "环境代理参数", exact: true }).click()
  await dialog.getByLabel("自定义 Host", { exact: true }).fill("staging.example.com")
  const save = dialog.getByRole("button", { name: "保存修改", exact: true })
  await save.scrollIntoViewIfNeeded()
  await expect(save).toBeInViewport()
  const bounds = await dialog.boundingBox()
  expect(bounds?.y).toBeGreaterThanOrEqual(0)
  expect(bounds!.y + bounds!.height).toBeLessThanOrEqual(640)
  await page.screenshot({ path: test.info().outputPath("environment-dialog.png"), fullPage: true, animations: "disabled" })
  await dialog.getByRole("button", { name: "取消", exact: true }).click()
  await page.getByRole("button", { name: "设置", exact: true }).click()
  const settings = page.getByRole("dialog", { name: "设置", exact: true })
  await settings.getByRole("tab", { name: "请求与日志", exact: true }).click()
  const viewport = settings.locator('[data-slot="scroll-area-viewport"]').first()
  const initialScroll = await viewport.evaluate(element => element.scrollTop)
  await viewport.hover({ position: { x: 40, y: 40 } })
  await page.mouse.wheel(0, 500)
  await expect.poll(() => viewport.evaluate(element => element.scrollTop)).toBeGreaterThan(initialScroll)
  await expect(settings.locator('[data-slot="scroll-area-scrollbar"][data-orientation="vertical"]')).toBeVisible()
  await viewport.evaluate(element => { element.scrollTop = 0 })
  await settings.getByRole("switch", { name: "记录代理请求", exact: true }).focus()
  await page.keyboard.press("PageDown")
  await expect.poll(() => viewport.evaluate(element => element.scrollTop)).toBeGreaterThan(0)
  await expect(settings.getByRole("tablist", { name: "设置分类", exact: true })).toBeInViewport()
  await expect(settings.getByRole("heading", { name: "设置", exact: true })).toBeInViewport()
  await settings.getByLabel("脱敏的查询参数", { exact: true }).fill("token, password")
  await expect(settings.getByRole("button", { name: "保存设置", exact: true })).toBeInViewport()
  await expect(settings.getByRole("tablist", { name: "设置分类", exact: true })).toBeInViewport()
  await page.screenshot({ path: test.info().outputPath("settings-scroll.png"), fullPage: true, animations: "disabled" })
})

test("项目配置可预览匹配、改写与最终转发地址", async ({ page }) => {
  await openProject(page)
  await page.getByRole("button", { name: "编辑项目", exact: true }).click()
  const dialog = page.getByRole("dialog", { name: "编辑项目", exact: true })
  await dialog.getByRole("button", { name: "路由预览", exact: true }).click()
  const path = dialog.getByLabel("请求路径", { exact: true })
  await path.fill("/storefront/api/orders")
  await expect(dialog.getByText("/api/orders", { exact: true })).toBeVisible()
  await expect(dialog.getByText("http://127.0.0.1:3000/api/orders", { exact: true })).toBeVisible()
  await path.fill("/elsewhere")
  await expect(dialog.getByText("请求路径不匹配此项目的匹配前缀", { exact: true })).toBeVisible()
  await dialog.getByRole("button", { name: "取消", exact: true }).click()
})

test("导入前展示项目与环境差异", async ({ page }) => {
  await page.getByRole("button", { name: "设置", exact: true }).click()
  const dialog = page.getByRole("dialog", { name: "设置", exact: true })
  await dialog.getByRole("tab", { name: "数据与备份", exact: true }).click()
  await dialog.getByLabel("选择配置文件", { exact: true }).setInputFiles({
    name: "import.json",
    mimeType: "application/json",
    buffer: Buffer.from(JSON.stringify({
      version: 1,
      projects: {
        storefront: {
          name: "storefront",
          listen: ":8080",
          path_prefix: true,
          strip_prefix: true,
          enabled: true,
          current: "development",
          environments: {
            development: { addr: "http://127.0.0.1:4000", desc: "" },
            prod: { addr: "http://prod.example.com", desc: "" },
          },
        },
      },
    })),
  })
  await expect(dialog.getByText("import.json", { exact: true })).toBeVisible()
  await expect(dialog.getByText("覆盖", { exact: true })).toBeVisible()
  await expect(dialog.getByText("+prod", { exact: false })).toBeVisible()
  await expect(dialog.getByText("~development", { exact: false })).toBeVisible()
  await expect(dialog.getByText("-staging、production", { exact: false })).toBeVisible()
  await dialog.getByRole("button", { name: "关闭", exact: true }).click()
})

test("环境可复制为新环境并保留连接配置", async ({ page }) => {
  await enableSampleEdits(page)
  await openProject(page)
  const source = page.getByRole("region", { name: "环境 development", exact: true })
  await source.getByRole("button", { name: "打开环境 development 的更多操作", exact: true }).click()
  await page.getByRole("menuitem", { name: "复制环境", exact: true }).click()
  const dialog = page.getByRole("dialog", { name: "复制环境", exact: true })
  await expect(dialog.getByLabel("环境名称", { exact: true })).toHaveValue("development-copy")
  await expect(dialog.getByLabel("后端地址", { exact: true })).toHaveValue("http://127.0.0.1:3000")
  await dialog.getByRole("button", { name: "添加环境", exact: true }).click()
  await expect(page.getByText("环境已添加", { exact: false })).toBeVisible()
  await expect(page.getByRole("region", { name: "环境 development-copy", exact: true })).toBeVisible()
})
