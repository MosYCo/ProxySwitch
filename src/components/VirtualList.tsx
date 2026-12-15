import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { layoutRows, visibleRowRange, type RowLayout } from "@/lib/virtualRows"

interface VirtualListProps<T> {
  items: readonly T[]
  getKey: (item: T) => string
  renderItem: (item: T, index: number) => ReactNode
  estimateSize: number
  overscan?: number
  className?: string
  label: string
}

interface VirtualRowProps {
  rowKey: string
  top: number
  position: number
  size: number
  observe: (key: string, element: HTMLElement) => void
  unobserve: (key: string, element: HTMLElement) => void
  children: ReactNode
}

function VirtualRow({ rowKey, top, position, size, observe, unobserve, children }: VirtualRowProps) {
  const ref = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    const element = ref.current
    if (!element) return
    observe(rowKey, element)
    return () => unobserve(rowKey, element)
  }, [rowKey, observe, unobserve])
  return <div ref={ref} data-virtual-key={rowKey} role="listitem" aria-posinset={position} aria-setsize={size} style={{ position: "absolute", top, left: 0, right: 0 }}>{children}</div>
}

// Windowed rendering for the log lists: rows are absolutely positioned from
// measured heights, and only the viewport plus a small overscan is in the DOM.
export function VirtualList<T>({ items, getKey, renderItem, estimateSize, overscan = 6, className, label }: VirtualListProps<T>) {
  const keys = useMemo(() => items.map(getKey), [items, getKey])
  const [heights, setHeights] = useState<Record<string, number>>({})
  const [range, setRange] = useState({ start: 0, end: 0 })
  const containerRef = useRef<HTMLDivElement>(null)
  const heightsRef = useRef<Record<string, number>>({})
  const heightCount = useRef(0)
  const elementsRef = useRef(new Map<string, HTMLElement>())
  const observerRef = useRef<ResizeObserver | null>(null)
  const viewportRef = useRef<HTMLElement | null>(null)
  const layout = useMemo(() => layoutRows(keys, heights, estimateSize), [keys, heights, estimateSize])
  const layoutRef = useRef<RowLayout>(layout)
  layoutRef.current = layout

  const updateRange = useCallback(() => {
    const viewport = viewportRef.current
    if (!viewport) return
    const next = visibleRowRange(layoutRef.current.rows, viewport.scrollTop, viewport.clientHeight, overscan)
    setRange(current => current.start === next.start && current.end === next.end ? current : next)
  }, [overscan])

  const recordHeights = useCallback((measured: Array<{ key: string; height: number }>) => {
    if (!measured.length) return
    const next = { ...heightsRef.current }
    const metrics = new Map(layoutRef.current.rows.map(row => [row.key, row]))
    const viewport = viewportRef.current
    let anchor = 0
    let changed = false
    for (const { key, height } of measured) {
      if (!Number.isFinite(height) || height <= 0) continue
      const previous = next[key]
      if (previous !== undefined && Math.abs(previous - height) < 0.5) continue
      if (previous === undefined) heightCount.current++
      next[key] = height
      changed = true
      const row = metrics.get(key)
      // Keep the content under the viewport stable when a row above it resizes.
      if (viewport && row && row.top < viewport.scrollTop) anchor += height - (previous ?? estimateSize)
    }
    if (!changed) return
    heightsRef.current = next
    if (viewport && Math.abs(anchor) >= 0.5) viewport.scrollTop += anchor
    setHeights(next)
  }, [estimateSize])

  useLayoutEffect(() => {
    // Find the ScrollArea viewport from the list element itself. Reading the
    // parent's ref here can be one commit early when a tab mounts its content.
    const viewport = containerRef.current?.closest<HTMLElement>('[data-slot="scroll-area-viewport"]') ?? null
    viewportRef.current = viewport
    if (!viewport) return
    let frame = 0
    const onScroll = () => {
      if (frame) return
      frame = requestAnimationFrame(() => { frame = 0; updateRange() })
    }
    viewport.addEventListener("scroll", onScroll, { passive: true })
    const resize = new ResizeObserver(updateRange)
    resize.observe(viewport)
    updateRange()
    return () => {
      viewport.removeEventListener("scroll", onScroll)
      resize.disconnect()
      if (frame) cancelAnimationFrame(frame)
    }
  }, [updateRange])

  useLayoutEffect(() => { updateRange() }, [layout, updateRange])

  // Log keys rotate as the cache evicts old rows; drop measurements that can no
  // longer be shown instead of keeping one entry per row the session ever saw.
  useEffect(() => {
    if (heightCount.current <= keys.length + 256) return
    const measured = heightsRef.current
    const current = new Set(keys)
    const stale = Object.keys(measured).filter(key => !current.has(key))
    if (stale.length === 0) return
    const next = { ...measured }
    for (const key of stale) delete next[key]
    heightsRef.current = next
    heightCount.current = Object.keys(next).length
    setHeights(next)
  }, [keys])

  useEffect(() => {
    const observer = new ResizeObserver(entries => {
      recordHeights(entries.flatMap(entry => {
        const element = entry.target as HTMLElement
        const key = element.dataset.virtualKey
        if (!key) return []
        const height = entry.borderBoxSize?.[0]?.blockSize ?? element.getBoundingClientRect().height
        return [{ key, height }]
      }))
    })
    observerRef.current = observer
    for (const [key, element] of elementsRef.current) {
      observer.observe(element)
      recordHeights([{ key, height: element.offsetHeight }])
    }
    return () => { observer.disconnect(); observerRef.current = null }
  }, [recordHeights])

  const observeRow = useCallback((key: string, element: HTMLElement) => {
    elementsRef.current.set(key, element)
    observerRef.current?.observe(element)
    recordHeights([{ key, height: element.offsetHeight }])
  }, [recordHeights])

  const unobserveRow = useCallback((key: string, element: HTMLElement) => {
    if (elementsRef.current.get(key) === element) elementsRef.current.delete(key)
    observerRef.current?.unobserve(element)
  }, [])

  if (items.length === 0) return null
  return <div ref={containerRef} role="list" aria-label={label} className={className} style={{ position: "relative", height: layout.total }}>
    {layout.rows.slice(range.start, range.end).map((row, offset) => {
      const index = range.start + offset
      return <VirtualRow key={row.key} rowKey={row.key} top={row.top} position={index + 1} size={items.length} observe={observeRow} unobserve={unobserveRow}>{renderItem(items[index], index)}</VirtualRow>
    })}
  </div>
}
