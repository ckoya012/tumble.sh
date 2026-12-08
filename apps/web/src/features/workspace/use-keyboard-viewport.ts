import { useMountEffect } from "../../shared/lib/use-mount-effect"

const HEIGHT = "--keyboard-viewport-height"
const TOP = "--keyboard-viewport-top"
const OPEN = "data-keyboard-open"
// Phone keyboards are 250px or taller; browser toolbars are about 50 to 110px.
const KEYBOARD_MIN_HEIGHT = 150

function isEditable(element: Element | null) {
  return (
    element instanceof HTMLTextAreaElement ||
    (element instanceof HTMLInputElement &&
      !["button", "checkbox", "radio", "file", "submit"].includes(element.type)) ||
    (element instanceof HTMLElement && element.isContentEditable)
  )
}

/**
 * Fits the fixed-height chat workspace to the area above the iOS on-screen keyboard.
 *
 * The page cannot scroll (`html:has(.workspace-shell)` in styles/features/refinements.css),
 * and the keyboard does not shrink `100dvh`, so without this the composer sits under the
 * keyboard. While the keyboard is open, `--keyboard-viewport-height` and
 * `--keyboard-viewport-top` describe the visible area and `<html data-keyboard-open>`
 * lets phones hide the header bar; styles/features/workspace-chrome.css sizes and offsets
 * the workspace with them. When it closes they are removed and the page is scrolled back
 * to the top in case the browser left it panned. While the keyboard opens, the active
 * answer keeps its bottom line in view.
 */
export function useKeyboardViewport() {
  useMountEffect(() => {
    const viewport = window.visualViewport
    if (!viewport) return
    const html = document.documentElement
    const clear = () => {
      html.style.removeProperty(HEIGHT)
      html.style.removeProperty(TOP)
      html.removeAttribute(OPEN)
    }
    const resize = () => {
      // iOS Safari shrinks innerHeight with the keyboard; the layout height stays put.
      // Browser toolbars (Chrome, Brave) and pinch zoom also shrink the visual viewport,
      // so only a large shrink while a text field is focused counts as the keyboard.
      const keyboardOpen =
        isEditable(document.activeElement) &&
        viewport.scale <= 1.01 &&
        html.clientHeight - viewport.height > KEYBOARD_MIN_HEIGHT
      if (keyboardOpen) {
        // pageTop includes any page scroll iOS applied to reveal the field, not just the
        // visual viewport's offset within the layout viewport.
        html.style.setProperty(HEIGHT, `${viewport.height}px`)
        html.style.setProperty(TOP, `${viewport.pageTop}px`)
        html.setAttribute(OPEN, "")
      } else {
        clear()
        if (window.scrollX || window.scrollY) window.scrollTo(0, 0)
      }
    }
    const fit = () => {
      // When the keyboard takes space, keep the line at the bottom of the answer in view
      // instead of letting the keyboard cover it. When space returns, keep the top still,
      // so a just-revealed follow-up prompt is not pushed back down.
      const list = document.querySelector<HTMLElement>(".conversation-panel[data-active] .turns")
      const before = list?.clientHeight ?? 0
      const readingBottom = list ? list.scrollTop + before : 0
      resize()
      if (list && list.clientHeight < before) list.scrollTop = readingBottom - list.clientHeight
    }
    // Some browsers send no resize once the keyboard animation ends; check again after it.
    let settle = 0
    const fitSoon = () => {
      window.requestAnimationFrame(fit)
      window.clearTimeout(settle)
      settle = window.setTimeout(fit, 350)
    }
    viewport.addEventListener("resize", fit)
    viewport.addEventListener("scroll", fit)
    window.addEventListener("scroll", fit)
    document.addEventListener("focusin", fitSoon)
    document.addEventListener("focusout", fitSoon)
    return () => {
      viewport.removeEventListener("resize", fit)
      viewport.removeEventListener("scroll", fit)
      window.removeEventListener("scroll", fit)
      document.removeEventListener("focusin", fitSoon)
      document.removeEventListener("focusout", fitSoon)
      window.clearTimeout(settle)
      clear()
    }
  })
}
