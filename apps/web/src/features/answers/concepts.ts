import { fromMarkdown } from "mdast-util-from-markdown"
import { mathFromMarkdown } from "mdast-util-math"
import { math } from "micromark-extension-math"
import type { Nodes } from "mdast"
import { ISLAND_TOKEN } from "./island-token"

export function conceptDirective(term: string) {
  return `:concept[${term.replace(/[\\[\]|]/g, "\\$&")}]{t="${ISLAND_TOKEN}" term="${encodeURIComponent(term)}"}`
}

export function citationDirective(number: string, url: string) {
  return `:cite[${number}]{t="${ISLAND_TOKEN}" href="${encodeURIComponent(url)}"}`
}

// Normalize provider-style LaTeX delimiters before Markdown consumes their escapes.
// Only explicit LaTeX commands qualify for the legacy bare-bracket fallback.
function mathAndConcepts(value: string): string {
  const normalized = value
    .replace(/\\\[([\s\S]*?)\\\]/g, (_, body: string) => `\n$$\n${body.trim()}\n$$\n`)
    .replace(/\\\(([\s\S]*?)\\\)/g, (_, body: string) => `$${body}$`)
    .replace(
      /^[ \t]*\[([^\n]*\\[a-zA-Z]+[^\n]*)\][ \t]*$/gm,
      (_, body: string) => `$$\n${body.trim()}\n$$`,
    )
    // Models put narrow no-break spaces between words ("What an\u202f[[ion]]\u202fIs"),
    // which nearly vanish in tightly tracked headings. Keep them only after digits, where
    // they group numbers and units ("96\u202f485\u202fC").
    .replace(/(?<!\d)\u202f/g, " ")
  return normalized
}

function normalizedMarkdown(value: string): string {
  let output = ""
  let prose = ""
  let fence: { character: string; length: number } | null = null
  function flush() {
    // Match each backtick run to the next run of exactly the same length.
    // A greedy regex can swallow prose BETWEEN two separate code spans.
    const runs = /`+/g
    let cursor = 0
    let opening: RegExpExecArray | null
    while ((opening = runs.exec(prose))) {
      output += mathAndConcepts(prose.slice(cursor, opening.index))
      let closing: RegExpExecArray | null
      let end = prose.length
      while ((closing = runs.exec(prose))) {
        if (closing[0].length === opening[0].length) {
          end = runs.lastIndex
          break
        }
      }
      output += prose.slice(opening.index, end)
      cursor = end
      if (!closing) break // Preserve incomplete streaming code spans as literal code.
    }
    output += mathAndConcepts(prose.slice(cursor))
    prose = ""
  }
  for (const line of value.split(/(?<=\n)/)) {
    const marker = /^ {0,3}(`{3,}|~{3,})(.*)/.exec(line)
    if (fence) {
      output += line
      if (
        marker &&
        marker[1][0] === fence.character &&
        marker[1].length >= fence.length &&
        !marker[2].trim()
      )
        fence = null
    } else if (marker) {
      flush()
      fence = { character: marker[1][0], length: marker[1].length }
      output += line
    } else {
      prose += line
    }
  }
  flush()
  return output
}

const normalize = (value: string) => value.trim().replace(/\s+/g, " ").toLowerCase()

interface ConceptRules {
  annotations?: string[]
  denied: Set<string>
  allowed?: Set<string>
}

interface LinkedPrefix {
  settings: string
  source: string
  output: string
  seen: Set<string>
}

function conceptRules(annotations: string[] | undefined, excluded: string[]): ConceptRules {
  return {
    annotations,
    denied: new Set(excluded.map(normalize)),
    allowed: annotations && new Set(annotations.map(normalize)),
  }
}

function applyEdits(
  source: string,
  edits: { start: number; end: number; text: string }[],
  to: number,
) {
  let output = ""
  let cursor = 0
  for (const edit of edits) {
    if (edit.start >= to) break
    output += source.slice(cursor, edit.start) + edit.text
    cursor = edit.end
  }
  return output + source.slice(cursor, to)
}

/**
 * Links one Markdown document. `seen` carries the first-15-terms rule across documents.
 * Returns every root block start where the document can later be split without changing
 * the parse, with the `seen` state before that block.
 */
function linkConcepts(source: string, rules: ConceptRules, seen: Set<string>) {
  const edits: { start: number; end: number; text: string }[] = []
  const checkpoints: { offset: number; seen: Set<string> }[] = []
  const mayDefine = source.includes("]:")
  if (!mayDefine && !source.includes("[[") && !source.includes("](") && !rules.annotations?.length)
    return { output: source, edits, checkpoints, defines: false }
  const { annotations, denied, allowed } = rules
  const tree = fromMarkdown(source, { extensions: [math()], mdastExtensions: [mathFromMarkdown()] })
  // Selection comes from the response/model; this is only a safety ceiling.
  const maxTerms = 15
  const safe = (term: string) => {
    const key = normalize(term)
    return (
      !!term &&
      [...term].length <= 120 &&
      !/[\[\]\r\n]/.test(term) &&
      !denied.has(key) &&
      (!allowed || allowed.has(key))
    )
  }
  // Quotes keep their text as written, but numbered citations inside them still become controls.
  function visit(node: Nodes, inHeading = false, inQuote = false) {
    const [label] = node.type === "link" ? node.children : []
    if (
      node.type === "link" &&
      node.position &&
      node.children.length === 1 &&
      label.type === "text" &&
      /^\d+$/.test(label.value) &&
      /^https?:\/\//i.test(node.url)
    ) {
      edits.push({
        start: node.position.start.offset!,
        end: node.position.end.offset!,
        text: citationDirective(label.value, node.url),
      })
      return
    }
    if (
      [
        "link",
        "linkReference",
        "image",
        "imageReference",
        "code",
        "inlineCode",
        "math",
        "inlineMath",
        "html",
      ].includes(node.type)
    )
      return
    if (node.type === "text" && node.position) {
      if (inQuote) return
      const start = node.position.start.offset!
      const end = node.position.end.offset!
      // Work on exact source spans, not decoded Markdown text (which may contain escapes).
      const raw = source.slice(start, end)
      const matches: { start: number; end: number; term: string; marker: boolean }[] = []
      const markers = [...raw.matchAll(/\[\[([^\[\]\r\n]+)\]\]/g)]
      for (const match of markers)
        matches.push({
          start: match.index!,
          end: match.index! + match[0].length,
          term: match[1].trim(),
          marker: true,
        })
      for (const term of inHeading ? [] : (annotations ?? [])) {
        if (!safe(term) || !term.trim() || term.length > 120) continue
        let offset = 0
        while ((offset = raw.indexOf(term, offset)) >= 0) {
          const finish = offset + term.length
          const boundary =
            !/^[\x00-\x7F]+$/.test(term) ||
            (!/[\p{L}\p{N}_]/u.test(raw[offset - 1] ?? "") &&
              !/[\p{L}\p{N}_]/u.test(raw[finish] ?? ""))
          if (
            boundary &&
            !markers.some((m) => offset >= m.index! && offset < m.index! + m[0].length)
          ) {
            matches.push({ start: offset, end: finish, term, marker: false })
          }
          offset = finish
        }
      }
      matches.sort((a, b) => a.start - b.start || b.end - a.end)
      let cursor = 0
      for (const match of matches) {
        if (match.start < cursor) continue
        const key = normalize(match.term)
        if (!inHeading && safe(match.term) && !seen.has(key) && seen.size < maxTerms) {
          edits.push({
            start: start + match.start,
            end: start + match.end,
            text: conceptDirective(match.term),
          })
          seen.add(key)
          cursor = match.end
        } else if (match.marker) {
          edits.push({ start: start + match.start, end: start + match.end, text: match.term })
          cursor = match.end
        }
      }
    } else if ("children" in node) {
      for (const child of node.children)
        visit(
          child as Nodes,
          inHeading || node.type === "heading",
          inQuote || node.type === "blockquote",
        )
    }
  }
  tree.children.forEach((block, index) => {
    // A root block that starts a complete line after an earlier block, and is not the
    // last block, is final: appending text cannot reopen or extend anything before it.
    const offset = block.position!.start.offset!
    if (index > 0 && index < tree.children.length - 1 && source[offset - 1] === "\n")
      checkpoints.push({ offset, seen: new Set(seen) })
    visit(block)
  })
  // Link reference definitions change how earlier and later blocks parse, wherever they appear.
  const defines = (node: Nodes): boolean =>
    node.type === "definition" ||
    ("children" in node && node.children.some((child) => defines(child as Nodes)))
  return {
    output: applyEdits(source, edits, source.length),
    edits,
    checkpoints,
    defines: mayDefine && defines(tree),
  }
}

/** Display-only links: raw answer and frozen branch context are never rewritten. */
export function conceptsToMarkdown(
  value: string,
  annotations?: string[],
  excluded: string[] = [],
): string {
  return linkConcepts(normalizedMarkdown(value), conceptRules(annotations, excluded), new Set())
    .output
}

/**
 * Same output as `conceptsToMarkdown`, for a response that grows by appending. Finished root
 * blocks are linked once; each call parses only the text after the last finished block.
 */
export function createConceptRenderer() {
  let prefix: LinkedPrefix = { settings: "", source: "", output: "", seen: new Set() }
  return (value: string, annotations?: string[], excluded: string[] = []): string => {
    const source = normalizedMarkdown(value)
    const settings = JSON.stringify([annotations ?? null, excluded])
    const rules = conceptRules(annotations, excluded)
    if (prefix.settings !== settings || !source.startsWith(prefix.source))
      prefix = { settings, source: "", output: "", seen: new Set() }
    const tail = source.slice(prefix.source.length)
    const linked = linkConcepts(tail, rules, new Set(prefix.seen))
    if (linked.defines) {
      const linkedAlone = prefix.source === ""
      prefix = { settings, source: "", output: "", seen: new Set() }
      return linkedAlone ? linked.output : linkConcepts(source, rules, new Set()).output
    }
    const output = prefix.output + linked.output
    const checkpoint = linked.checkpoints.at(-1)
    if (checkpoint) {
      prefix = {
        settings,
        source: prefix.source + tail.slice(0, checkpoint.offset),
        output: prefix.output + applyEdits(tail, linked.edits, checkpoint.offset),
        seen: checkpoint.seen,
      }
    }
    return output
  }
}
