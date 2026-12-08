import "@testing-library/jest-dom/vitest"
import { configure } from "@testing-library/react"
// Lazy answer chunks load inside findBy windows; 1s is too tight with one jsdom worker per file.
configure({ asyncUtilTimeout: 5000 })

// jsdom has no native CSS feature detection. Keep ui-sdk on its JS sizing fallback
// rather than claiming support for layout features jsdom cannot render.
if (typeof CSS !== "undefined" && typeof CSS.supports !== "function") {
  Object.defineProperty(CSS, "supports", { configurable: true, writable: true, value: () => false })
}

const values = new Map<string, string>()
const storage: Storage = {
  get length() {
    return values.size
  },
  clear: () => values.clear(),
  getItem: (key) => values.get(key) ?? null,
  key: (index) => [...values.keys()][index] ?? null,
  removeItem: (key) => {
    values.delete(key)
  },
  setItem: (key, value) => {
    values.set(key, String(value))
  },
}

Object.defineProperty(window, "localStorage", { configurable: true, value: storage })

class ImmediateIntersectionObserver {
  private records: IntersectionObserverEntry[] = []

  constructor(private readonly callback: IntersectionObserverCallback) {}

  observe(target: Element) {
    const bounds = target.getBoundingClientRect()
    const entry = {
      boundingClientRect: bounds,
      intersectionRatio: 1,
      intersectionRect: bounds,
      isIntersecting: true,
      rootBounds: null,
      target,
      time: performance.now(),
    } as IntersectionObserverEntry
    this.records = [entry]
    this.callback([entry], this as unknown as IntersectionObserver)
  }

  takeRecords() {
    return this.records.splice(0)
  }

  disconnect() {}
  unobserve() {}
}

Object.defineProperty(globalThis, "IntersectionObserver", {
  configurable: true,
  value: ImmediateIntersectionObserver,
})

// jsdom does not implement modal dialog methods; native focus trapping is browser-tested.
HTMLDialogElement.prototype.showModal = function () {
  this.setAttribute("open", "")
}
HTMLDialogElement.prototype.close = function () {
  this.removeAttribute("open")
}
