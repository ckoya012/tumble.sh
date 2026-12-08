import { requestErrorMessage } from "../../shared/lib/request-error-message"
import { Button } from "@ui-sdk/react/button"
import { Field, FieldLabel, FieldDescription } from "@ui-sdk/react/field"
import { Textarea } from "@ui-sdk/react/textarea"
import { RoadmapEntry } from "../roadmaps/RoadmapEntry"
import { rememberFreshExploration } from "../workspace/fresh-exploration"
import { preloadAnswerRenderer } from "../answers/answer-renderer"
import { ContinueExploring } from "./ContinueExploring"
import { WhatsNew } from "./WhatsNew"
import { Help } from "../../shared/ui/Help"
import { KnowledgeBaseInfo } from "../knowledge-bases/KnowledgeBaseInfo"
import { KnowledgeBaseSelect } from "../knowledge-bases/KnowledgeBaseSelect"
import { useState, type FormEvent } from "react"
import { createExploration, type KnowledgeBase } from "../../shared/lib/api"
import { rememberExploration, rememberToken } from "../../shared/lib/storage"
import { navigate } from "../../app/use-location"
import { pendingStarts, explorationPath } from "../../app/navigation"

export function Landing() {
  const [topic, setTopic] = useState("")
  const [knowledgeBase, setKnowledgeBase] = useState<KnowledgeBase>("general")
  const [creating, setCreating] = useState(false)
  const [error, setError] = useState<string | null>(null)

  async function submit(event: FormEvent) {
    event.preventDefault()
    await startLearning(topic, knowledgeBase)
  }

  async function startLearning(value: string, policy: KnowledgeBase) {
    const question = value.trim()
    if (!question || creating) return
    preloadAnswerRenderer()
    setCreating(true)
    setError(null)
    try {
      const created = await createExploration(question, undefined, policy)
      rememberToken(created.exploration_id, created.write_token)
      rememberExploration({
        explorationId: created.exploration_id,
        nodeId: created.root_node_id,
        title: question,
      })
      rememberFreshExploration(created)
      pendingStarts.set(created.root_node_id, question)
      navigate(explorationPath(created.exploration_id, created.root_node_id))
    } catch (cause) {
      setError(requestErrorMessage(cause))
      setCreating(false)
    }
  }

  return (
    <div className="landing-shell">
      <header className="landing-header">
        <Help />
      </header>
      <main className="landing" id="main">
        <section className="hero" aria-labelledby="landing-title">
          <h1 id="landing-title">
            Follow your
            <br />
            curiosity.
          </h1>
          <p className="hero-dek">
            Ask a question, then follow concepts in the answer to explore further.
          </p>
          <form className="landing-prompt-form" onSubmit={submit}>
            <div className="knowledge-picker landing-knowledge-picker">
              <div className="knowledge-label-row">
                <label htmlFor="knowledge-base">Knowledge base</label>
                <KnowledgeBaseInfo />
              </div>
              <KnowledgeBaseSelect
                id="knowledge-base"
                value={knowledgeBase}
                disabled={creating}
                onChange={setKnowledgeBase}
              />
            </div>
            <Field name="topic" className="landing-question-field">
              <div className="landing-prompt-heading">
                <FieldLabel htmlFor="topic">What do you want to understand?</FieldLabel>
                <FieldDescription render={<span />}>
                  {topic.length.toLocaleString()} / 500
                </FieldDescription>
              </div>
              <div className="prompt-card">
                <Textarea
                  autoResize
                  submitShortcut="enter"
                  onKeyDownCapture={(event) => {
                    // Keep IME confirmation out of the SDK's Enter-to-submit handler.
                    if (
                      event.key === "Enter" &&
                      (event.nativeEvent.isComposing || event.keyCode === 229)
                    )
                      event.stopPropagation()
                  }}
                  id="topic"
                  autoFocus
                  maxLength={500}
                  rows={3}
                  value={topic}
                  disabled={creating}
                  onValueChange={(value, details) => {
                    if (value.length > 500) details.cancel()
                    else setTopic(value)
                  }}
                  placeholder="For example, how does a battery store energy?"
                />
                <div className="landing-prompt-toolbar">
                  <Button
                    type="submit"
                    data-agent-confirm="Creates an exploration and sends your question for processing"
                    className="primary-button"
                    disabled={!topic.trim() || creating}
                  >
                    {creating ? "Starting…" : "Start learning"}
                  </Button>
                </div>
              </div>
            </Field>
          </form>
          {error && (
            <p className="form-error" role="alert">
              {error}
            </p>
          )}
        </section>

        <div className="landing-discovery">
          <WhatsNew />
          <ContinueExploring />
          <RoadmapEntry title="Explore learning roadmaps" />
        </div>
      </main>
    </div>
  )
}
