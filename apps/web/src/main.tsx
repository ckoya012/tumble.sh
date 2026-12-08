import { fetchKnowledgeBases } from "./shared/lib/api"
import { StrictMode } from "react"
import { createRoot } from "react-dom/client"
import App from "./app/App"
import "./styles.css"
import { connectUiAgent } from "./shared/lib/ui-agent"

// Bootstrap metadata without blocking chat rendering; opening the picker retries failures.
void fetchKnowledgeBases().catch(() => {})
const disconnectUiAgent = connectUiAgent()
if (import.meta.hot) import.meta.hot.dispose(disconnectUiAgent)

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
)
