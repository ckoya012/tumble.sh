import ts from "typescript"
import { expect, it } from "vitest"

// The single sanctioned passive effect: mount-time setup with replay-safe cleanup.
const allowed = new Set(["/apps/web/src/shared/lib/use-mount-effect.ts"])

it("keeps passive effects out of components and hooks", () => {
  const modules = import.meta.glob<string>("/apps/web/src/**/*.{ts,tsx}", {
    eager: true,
    query: "?raw",
    import: "default",
  })
  expect(Object.keys(modules).some((path) => path.endsWith(".tsx"))).toBe(true)
  expect(Object.keys(modules).some((path) => path.endsWith(".ts"))).toBe(true)
  const violations: string[] = []
  for (const [path, contents] of Object.entries(modules)) {
    if (allowed.has(path)) continue
    const source = ts.createSourceFile(
      path,
      contents,
      ts.ScriptTarget.Latest,
      true,
      path.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS,
    )
    function visit(node: ts.Node) {
      if (
        ts.isImportDeclaration(node) &&
        ts.isStringLiteral(node.moduleSpecifier) &&
        node.moduleSpecifier.text === "react"
      ) {
        const bindings = node.importClause?.namedBindings
        if (
          bindings &&
          ts.isNamedImports(bindings) &&
          bindings.elements.some(
            (binding) => (binding.propertyName ?? binding.name).text === "useEffect",
          )
        ) {
          violations.push(`${path} imports useEffect`)
        }
      }
      if (
        ts.isCallExpression(node) &&
        ((ts.isIdentifier(node.expression) && node.expression.text === "useEffect") ||
          (ts.isPropertyAccessExpression(node.expression) &&
            node.expression.name.text === "useEffect"))
      ) {
        violations.push(`${path} calls useEffect`)
      }
      ts.forEachChild(node, visit)
    }
    visit(source)
  }
  expect(violations).toEqual([])
})
