export interface DiagramRect {
  left: number
  right: number
  top: number
  bottom: number
  cx: number
  cy: number
}

/** Preserve topic order in two contiguous columns, leaving the center lane empty. */
export function topicBranchSlot(index: number, count: number) {
  const split = Math.ceil(count / 2)
  return index < split ? { column: 1, row: index + 1 } : { column: 3, row: index - split + 1 }
}

/** Shared trunks stay in the gutter; each leaf connects at its nearest horizontal edge. */
export function sectionBranchPaths(source: DiagramRect, targets: DiagramRect[]): string[] {
  const paths: string[] = []
  for (const side of ["left", "right"] as const) {
    const leaves = targets.filter((target) =>
      side === "left" ? target.cx < source.cx : target.cx >= source.cx,
    )
    if (!leaves.length) continue
    const sourceX = side === "left" ? source.left : source.right
    const inner =
      side === "left"
        ? Math.max(...leaves.map((leaf) => leaf.right))
        : Math.min(...leaves.map((leaf) => leaf.left))
    const trunk = (sourceX + inner) / 2
    const top = Math.min(source.cy, ...leaves.map((leaf) => leaf.cy))
    const bottom = Math.max(source.cy, ...leaves.map((leaf) => leaf.cy))
    paths.push(`M${sourceX},${source.cy} H${trunk}`)
    if (top !== bottom) paths.push(`M${trunk},${top} V${bottom}`)
    for (const leaf of leaves)
      paths.push(`M${trunk},${leaf.cy} H${side === "left" ? leaf.right : leaf.left}`)
  }
  return paths
}
