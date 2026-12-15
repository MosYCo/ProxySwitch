import { ShieldCheck } from "lucide-react"
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog"
import type { ProtectedSwitchPreview } from "@/lib/protectedSwitch"

interface ProtectedSwitchDialogProps {
  request: ProtectedSwitchPreview | null
  onCancel: () => void
  onConfirm: () => void
  confirming?: boolean
}

// Cancelling nothing but closes the dialog: no command is sent, so the current
// environment stays unchanged. The backend also rejects a bare request.
export function ProtectedSwitchDialog({ request, onCancel, onConfirm, confirming = false }: ProtectedSwitchDialogProps) {
  return (
    <AlertDialog open={!!request} onOpenChange={(open) => { if (!open) onCancel() }}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle className="flex items-center gap-2">
            <ShieldCheck className="size-4 text-warning" />切换到受保护环境？
          </AlertDialogTitle>
          <AlertDialogDescription>
            该环境已被显式标记为受保护。请核对项目、目标环境和后端地址后再切换。
          </AlertDialogDescription>
        </AlertDialogHeader>
        {request && (
          <dl className="space-y-2.5 rounded-lg border bg-muted/40 px-4 py-3 text-sm">
            <div className="flex flex-wrap items-baseline justify-between gap-2">
              <dt className="text-muted-foreground">项目</dt>
              <dd className="font-medium">{request.project}</dd>
            </div>
            <div className="flex flex-wrap items-baseline justify-between gap-2">
              <dt className="text-muted-foreground">环境</dt>
              <dd className="font-medium">{request.from || "未选择"} → <span className="text-warning">{request.to}</span></dd>
            </div>
            <div>
              <dt className="mb-1 text-muted-foreground">目标后端地址</dt>
              <dd><code className="block select-text break-all rounded-md border border-warning/25 bg-warning/5 px-2.5 py-2 text-[13px] leading-5">{request.addr}</code></dd>
            </div>
          </dl>
        )}
        <AlertDialogFooter>
          <AlertDialogCancel disabled={confirming}>取消</AlertDialogCancel>
          <AlertDialogAction
            disabled={confirming}
            onClick={(event) => { event.preventDefault(); onConfirm() }}
          >
            {confirming ? "正在切换" : "确认切换"}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}
