import { ArrowRight, History, Undo2 } from "lucide-react"
import type { Project, SwitchRecord } from "@/api"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Card } from "@/components/ui/card"
import { previousSwitch } from "@/lib/switchHistory"

interface SwitchHistoryPanelProps {
  project: Project
  records: SwitchRecord[]
  onSwitchBack: (environment: string) => void
  disabled?: boolean
}

function formatSwitchTime(value: string) {
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return value
  return date.toLocaleString("zh-CN", {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  })
}

// Only the most recent record whose target is still selected and whose source
// still exists can be rolled back; older entries are informational.
export function SwitchHistoryPanel({ project, records, onSwitchBack, disabled = false }: SwitchHistoryPanelProps) {
  const projectRecords = records.filter((record) => record.project === project.name)
  if (projectRecords.length === 0) return null
  const previous = previousSwitch(project, projectRecords)

  return (
    <Card className="gap-0 p-5" role="region" aria-label="切换历史">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <h2 className="flex items-center gap-2 text-[15px] font-semibold"><History className="size-4 text-primary" />切换历史</h2>
          <p className="mt-1.5 text-xs leading-5 text-muted-foreground">本项目最近 {projectRecords.length} 次切换；全部历史最多保留 20 条，失败或取消的切换不会记录。</p>
        </div>
        {previous && (
          <Button variant="outline" size="sm" onClick={() => onSwitchBack(previous.from)} disabled={disabled}>
            <Undo2 className="size-3.5" />切回 {previous.from}
          </Button>
        )}
      </div>
      <ul className="mt-4 divide-y border-t">
        {projectRecords.slice(0, 5).map((record, index) => (
          <li key={`${record.at}-${record.to}-${index}`} className="flex flex-wrap items-center justify-between gap-2 py-2.5 text-sm">
            <span className="flex min-w-0 flex-wrap items-center gap-2">
              <span className="text-muted-foreground">{record.from || "未选择"}</span>
              <ArrowRight className="size-3.5 text-muted-foreground/60" />
              <span className="font-medium">{record.to}</span>
            </span>
            <span className="flex items-center gap-2 text-xs text-muted-foreground">
              <Badge variant={record.result === "applied" ? "secondary" : "outline"} className="font-normal">
                {record.result === "applied" ? "已应用" : "仅保存"}
              </Badge>
              <time dateTime={record.at}>{formatSwitchTime(record.at)}</time>
            </span>
          </li>
        ))}
      </ul>
    </Card>
  )
}
