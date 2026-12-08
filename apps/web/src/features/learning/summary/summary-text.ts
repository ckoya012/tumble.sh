/** Remove only redundant trailing source labels matching the structured references. */
export function summaryItemText(text: string, sources: number[]): string {
  const annotation = text.match(/\s*\[\s*sources?\s*:?\s+(\d+(?:\s*,\s*\d+)*)\s*\]\s*$/i)
  if (!annotation) return text
  const inline = [...new Set(annotation[1].split(",").map((value) => Number(value.trim())))].sort(
    (a, b) => a - b,
  )
  const structured = [...new Set(sources)].sort((a, b) => a - b)
  if (
    !inline.length ||
    inline.length !== structured.length ||
    inline.some((value, index) => value !== structured[index])
  )
    return text
  return text.slice(0, annotation.index).trimEnd()
}
