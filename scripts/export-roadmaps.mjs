// Run with Bun. TypeScript definitions remain the only authored roadmap source.
import { readFileSync, writeFileSync, renameSync } from "node:fs"
import { fileURLToPath } from "node:url"
import { roadmapCatalog } from "../apps/web/src/features/roadmaps/definitions/catalog.ts"

const target = fileURLToPath(new URL("../apps/api/roadmaps.generated.json", import.meta.url))
const content = `${JSON.stringify({ format_version: 1, roadmaps: roadmapCatalog }, null, 2)}\n`
let current = null
try {
  current = readFileSync(target, "utf8")
} catch {
  /* First generation creates the artifact. */
}
if (current !== content) {
  if (process.argv.includes("--check")) {
    console.error("Server roadmap catalog is stale. Run: bun run roadmaps:generate")
    process.exit(1)
  }
  const temporary = `${target}.${process.pid}.tmp`
  writeFileSync(temporary, content)
  renameSync(temporary, target)
  console.log("Generated apps/api/roadmaps.generated.json from typed roadmap definitions.")
}
