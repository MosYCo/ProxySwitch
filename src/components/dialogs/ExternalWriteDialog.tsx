import { useEffect, useState } from "react"
import { AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle } from "@/components/ui/alert-dialog"
import { setExternalWriteHandler, type ExternalWritePreview } from "@/lib/externalWrite"

interface Request {
  preview: ExternalWritePreview
  resolve: (confirmed: boolean) => void
}

export function ExternalWriteDialog() {
  const [request, setRequest] = useState<Request | null>(null)

  useEffect(() => {
    setExternalWriteHandler((preview) => new Promise<boolean>((resolve) => setRequest({ preview, resolve })))
    return () => setExternalWriteHandler(null)
  }, [])

  const finish = (confirmed: boolean) => {
    request?.resolve(confirmed)
    setRequest(null)
  }

  return <AlertDialog open={!!request} onOpenChange={(open) => { if (!open) finish(false) }}>
    <AlertDialogContent>
      <AlertDialogHeader>
        <AlertDialogTitle>写入外部 Caddy？</AlertDialogTitle>
        <AlertDialogDescription>此操作需要本次确认，不会记住或授权其他修改。</AlertDialogDescription>
      </AlertDialogHeader>
      {request && <div className="space-y-3 text-sm">
        <p className="break-all">本次操作：<strong>{request.preview.operation}</strong></p>
        <p className="break-all">目标管理接口：<code className="select-text">{request.preview.target}</code></p>
        <p className="break-all text-xs text-muted-foreground">管理地址：{request.preview.current_admin || "未设置"} → {request.preview.next_admin || "未设置"}</p>
        <p className="text-xs leading-6 text-muted-foreground">将用本应用的完整运行配置替换该实例当前配置，覆盖其中 {request.preview.projects} 个已启用项目的路由和外部自定义路由。确认只对本次操作有效；取消或期间任何配置、目标、运行状态变化都会终止本次写入。</p>
      </div>}
      <AlertDialogFooter>
        <AlertDialogCancel>取消</AlertDialogCancel>
        <AlertDialogAction onClick={(event) => { event.preventDefault(); finish(true) }}>确认写入</AlertDialogAction>
      </AlertDialogFooter>
    </AlertDialogContent>
  </AlertDialog>
}
