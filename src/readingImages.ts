// Lake 1.71 gives each viewer its own image observer. Its callback starts
// loading a card once and then unobserves it, even during a fast scroll.
type OnImage = (entry: IntersectionObserverEntry, observer: ImageObserver) => void

export interface ImageObserver {
  observe(target: Element, onImage: OnImage): void
  unobserve(target: Element): void
}

const fastPixelsPerMs = 6
const settleMs = 32
const maxWaitMs = 96

export function scheduleReadingImages(observer: ImageObserver) {
  const { observe, unobserve } = observer
  const pending = new Map<Element, { show: () => void; deadline: number }>()
  let lastTop = 0
  let lastTime = 0
  let fastUntil = 0
  let frame = 0

  function scroll(top: number) {
    const now = performance.now()
    const elapsed = Math.max(8, now - lastTime)
    fastUntil = Math.abs(top - lastTop) > elapsed * fastPixelsPerMs ? now + settleMs : 0
    lastTop = top
    lastTime = now
  }

  function flush() {
    frame = 0
    const now = performance.now()
    for (const [target, { show, deadline }] of pending) {
      // Tall screenshots that stay on screen must load even during a fling.
      if (now < fastUntil && now < deadline) continue
      pending.delete(target)
      show()
    }
    if (pending.size) frame = requestAnimationFrame(flush)
  }

  observer.observe = (target, onImage) => {
    observe(target, (entry, source) => {
      if (!entry.isIntersecting) {
        pending.delete(target)
        return
      }
      const now = performance.now()
      if (now >= fastUntil) {
        onImage(entry, source)
        return
      }
      pending.set(target, { show: () => onImage(entry, source), deadline: now + maxWaitMs })
      if (!frame) frame = requestAnimationFrame(flush)
    })
  }
  observer.unobserve = (target) => {
    pending.delete(target)
    unobserve(target)
  }

  return {
    scroll,
    dispose() {
      cancelAnimationFrame(frame)
      pending.clear()
      observer.observe = observe
      observer.unobserve = unobserve
    },
  }
}
