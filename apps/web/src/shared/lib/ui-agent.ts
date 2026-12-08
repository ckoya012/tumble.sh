import { createAgent, registerTools } from "@ui-sdk/react/agent"

const uiAgent = createAgent({
  allow: (step) => !step.confirm || window.confirm(step.confirm),
})

export function connectUiAgent() {
  return registerTools(uiAgent, {
    allow: () => true,
  })
}
