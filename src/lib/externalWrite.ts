import { invoke } from "@tauri-apps/api/core"

export interface ExternalWritePreview {
  token: string
  operation: string
  target: string
  current_admin: string
  next_admin: string
  projects: number
}

type Handler = (preview: ExternalWritePreview) => Promise<boolean>

let handler: Handler | null = null

export function setExternalWriteHandler(next: Handler | null) {
  handler = next
}

// The backend attaches this marker only after preparing this exact operation and
// snapshotting the saved configuration and the live external runtime.
export function externalWritePreview(error: unknown): ExternalWritePreview | null {
  const text = error instanceof Error ? error.message : String(error)
  const marker = "EXTERNAL_WRITE:"
  const index = text.indexOf(marker)
  if (index < 0) return null
  try {
    const value = JSON.parse(text.slice(index + marker.length)) as Partial<ExternalWritePreview>
    return typeof value.token === "string" && typeof value.target === "string" ? value as ExternalWritePreview : null
  } catch {
    return null
  }
}

async function resolve(token: string, confirmed: boolean) {
  try { await invoke("resolve_external_write", { token, confirmed }) } catch (error) { if (confirmed) throw error }
}

export async function runExternalWrite<T>(action: (token?: string) => Promise<T>): Promise<T> {
  try {
    return await action()
  } catch (error) {
    const preview = externalWritePreview(error)
    if (!preview) throw error
    if (!handler) {
      await resolve(preview.token, false)
      throw new Error("需要确认外部写入，但当前界面无法打开确认对话框，未写入任何内容")
    }
    if (!(await handler(preview))) {
      await resolve(preview.token, false)
      throw new Error("已取消对外部 Caddy 的写入，运行配置未修改")
    }
    // The confirmation is one operation, one target and one snapshot; the retry
    // recomputes everything and fails instead of writing if any of it changed.
    await resolve(preview.token, true)
    try {
      return await action(preview.token)
    } catch (error) {
      if (externalWritePreview(error)) throw new Error("写入确认期间配置已变化，请重新执行操作")
      throw error
    }
  }
}
