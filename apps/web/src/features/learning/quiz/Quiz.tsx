import { useMountEffect } from "../../../shared/lib/use-mount-effect"
import { useCallback, useLayoutEffect, useId, useRef, useState } from "react"
import { createQuiz, gradeQuiz, type LearningQuiz, type QuizGrade } from "../../../shared/lib/api"
import { QuizTiming } from "./quiz-latency"
import { AnswerActionIcon } from "../../answers/AnswerActionIcon"
import { LearningDialog } from "../../../shared/ui/LearningDialog"

export function Quiz({
  explorationId,
  turnId,
  token,
}: {
  explorationId: string
  turnId: string
  token: string
}) {
  return (
    <LearningDialog
      label="Quiz"
      title="Check your understanding"
      className="turn-action"
      showLabel={false}
      icon={<AnswerActionIcon name="quiz" />}
    >
      <QuizActivity explorationId={explorationId} turnId={turnId} token={token} />
    </LearningDialog>
  )
}
function QuizActivity({
  explorationId,
  turnId,
  token,
}: {
  explorationId: string
  turnId: string
  token: string
}) {
  const [quiz, setQuiz] = useState<LearningQuiz | null>(null)
  const [choices, setChoices] = useState<number[]>([])
  const [result, setResult] = useState<QuizGrade | null>(null)
  const [operation, setOperation] = useState<"prepare" | "grade" | null>(null)
  const busy = operation !== null
  const preparing = operation === "prepare"
  const [error, setError] = useState<string | null>(null)
  const request = useRef<AbortController | null>(null)
  const latency = useRef<QuizTiming | null>(null)
  const focusResult = useCallback((element: HTMLHeadingElement | null) => {
    element?.focus()
  }, [])
  const id = useId()
  useMountEffect(() => () => {
    request.current?.abort()
    latency.current?.finish("cancelled")
  })
  useLayoutEffect(() => {
    if (!quiz || !latency.current) return
    const timing = latency.current
    timing.mark("react_commit")
    if (document.visibilityState !== "visible" || typeof requestAnimationFrame !== "function") {
      timing.finish("success")
      return
    }
    const frame = requestAnimationFrame(() => {
      timing.mark("render_opportunity")
      timing.finish("success")
    })
    // Hidden tabs can pause animation frames; never invent a paint measurement.
    const timeout = window.setTimeout(() => timing.finish("success"), 1500)
    return () => {
      cancelAnimationFrame(frame)
      window.clearTimeout(timeout)
      timing.finish("success")
    }
  }, [quiz])
  async function perform(action: "prepare" | "grade") {
    if (request.current) return
    if (action === "prepare") latency.current = new QuizTiming()
    const controller = new AbortController()
    request.current = controller
    setOperation(action)
    setError(null)
    try {
      if (action === "grade" && quiz) {
        const graded = await gradeQuiz(explorationId, quiz.id, choices, token, controller.signal)
        if (!controller.signal.aborted) setResult(graded)
      } else {
        let preview: LearningQuiz | null = null
        const saved = await createQuiz(
          explorationId,
          turnId,
          token,
          controller.signal,
          latency.current ?? undefined,
          (questions) => {
            if (controller.signal.aborted) return
            preview = questions
            latency.current?.mark("state_queued")
            setQuiz(questions)
            setChoices(questions.questions.map(() => -1))
          },
        )
        if (!controller.signal.aborted) {
          latency.current?.mark("state_queued")
          setQuiz(saved)
          if (
            !preview ||
            JSON.stringify((preview as LearningQuiz).questions) !== JSON.stringify(saved.questions)
          )
            setChoices(saved.questions.map(() => -1))
        }
      }
    } catch (cause) {
      if (action === "prepare")
        latency.current?.finish(controller.signal.aborted ? "cancelled" : "failed")
      if (!controller.signal.aborted) {
        setError(cause instanceof Error ? cause.message : "Couldn't load this quiz. Try again.")
        if (action === "prepare") {
          setQuiz(null)
          setChoices([])
        }
      }
    } finally {
      if (!controller.signal.aborted) {
        request.current = null
        setOperation(null)
      }
    }
  }
  return (
    <>
      <p className="learning-note">
        Practice questions based on this saved answer version. Generated questions can contain
        mistakes.
      </p>
      {!quiz && (
        <button
          className="learning-primary quiz-start"
          type="button"
          disabled={busy}
          aria-busy={busy}
          onClick={() => void perform("prepare")}
        >
          {busy && (
            <svg
              className="learning-search-spinner quiz-loading-spinner"
              width="18"
              height="18"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.7"
              strokeLinecap="round"
              aria-hidden="true"
            >
              <circle cx="12" cy="12" r="9" opacity=".2" />
              <path d="M12 3a9 9 0 0 1 9 9" />
            </svg>
          )}
          {busy ? "Preparing quiz…" : "Start quiz"}
        </button>
      )}
      {error && <p role="alert">{error}</p>}
      {busy && (
        <p className="sr-only" role="status">
          {preparing ? "Preparing quiz" : "Checking answers"}
        </p>
      )}
      {quiz && (
        <form
          onSubmit={(event) => {
            event.preventDefault()
            if (!busy && !result && choices.every((choice) => choice >= 0)) void perform("grade")
          }}
        >
          {quiz.questions.map((question, index) => (
            <fieldset
              key={index}
              data-outcome={
                result
                  ? result.feedback[index].selected === result.feedback[index].correct
                    ? "correct"
                    : "incorrect"
                  : undefined
              }
              disabled={(busy && !preparing) || !!result}
            >
              <legend>
                {index + 1}. {question.question}
              </legend>
              {question.choices.map((choice, choiceIndex) => (
                <label className="quiz-choice" key={choiceIndex}>
                  <input
                    type="radio"
                    name={`${id}-${index}`}
                    value={choiceIndex}
                    checked={choices[index] === choiceIndex}
                    onChange={() =>
                      setChoices((previous) =>
                        previous.map((value, i) => (i === index ? choiceIndex : value)),
                      )
                    }
                  />
                  <span>{choice}</span>
                </label>
              ))}
              {result && (
                <div className="quiz-feedback">
                  <p>
                    <strong>
                      {result.feedback[index].selected === result.feedback[index].correct
                        ? "Correct."
                        : "Not quite."}
                    </strong>{" "}
                    Correct answer: {question.choices[result.feedback[index].correct]}
                  </p>
                  <p>{result.feedback[index].explanation}</p>
                </div>
              )}
            </fieldset>
          ))}
          {!result && (
            <button
              className="learning-primary"
              type="submit"
              disabled={busy || choices.some((choice) => choice < 0)}
            >
              {preparing ? "Finishing quiz…" : busy ? "Checking…" : "Check answers"}
            </button>
          )}
        </form>
      )}
      {result && (
        <section>
          <h3 ref={focusResult} tabIndex={-1} role="status">
            Score: {result.score} of {result.total} correct
          </h3>
          <button
            type="button"
            className="learning-primary"
            onClick={() => {
              setResult(null)
              setChoices(quiz!.questions.map(() => -1))
            }}
          >
            Practice again
          </button>
        </section>
      )}
    </>
  )
}
