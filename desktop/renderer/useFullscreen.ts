import { useEffect, useRef, useState } from "react";

/** Try on load, then silently retry once on the first eligible user gesture.
 * Stop after that gesture, including a manual toggle, so Escape stays final. */
export function armDefaultFullscreen(
  target: Document,
  request: () => Promise<boolean>,
  complete: () => void,
): () => void {
  let cancelled = false;
  const capture = { capture: true };
  const detach = () => {
    target.removeEventListener("pointerup", retry, capture);
    target.removeEventListener("keydown", retry, capture);
  };
  const retry = (event: Event) => {
    if (cancelled) return;
    if (event.type === "keydown") {
      const key = event as KeyboardEvent;
      if (key.repeat || key.key === "Escape" || key.ctrlKey || key.altKey || key.metaKey) return;
    }
    cancelled = true;
    detach();
    complete();
    if ((event.target as Element | null)?.closest?.("[data-fullscreen-toggle]")) return;
    void request();
  };
  // Listen immediately: a browser may leave the initial request pending until
  // after the first click. Fullscreen must be requested within that gesture.
  target.addEventListener("pointerup", retry, capture);
  target.addEventListener("keydown", retry, capture);
  void request().then((entered) => {
    if (cancelled) return;
    if (entered) {
      cancelled = true;
      detach();
      complete();
    }
  });
  return () => { cancelled = true; detach(); };
}

export function useFullscreen(preferFullscreen: boolean | undefined) {
  const [active, setActive] = useState(Boolean(document.fullscreenElement));
  const attempted = useRef(false);
  const supported = Boolean(document.fullscreenEnabled && document.documentElement.requestFullscreen);
  useEffect(() => {
    const changed = () => setActive(Boolean(document.fullscreenElement));
    document.addEventListener("fullscreenchange", changed);
    return () => document.removeEventListener("fullscreenchange", changed);
  }, []);
  async function enter(): Promise<boolean> {
    if (document.fullscreenElement) return true;
    // Do not suppress an activated request while the startup attempt is still
    // pending: deferring it would lose the browser's transient user activation.
    try {
      await document.documentElement.requestFullscreen({ navigationUI: "hide" });
      return true;
    } catch {
      return false;
    }
  }
  useEffect(() => {
    if (!preferFullscreen || attempted.current || !supported) return;
    return armDefaultFullscreen(document, enter, () => { attempted.current = true; });
  }, [preferFullscreen, supported]);
  return {
    active, supported,
    toggle: async () => {
      attempted.current = true;
      if (document.fullscreenElement) {
        try { await document.exitFullscreen(); } catch { /* Browser keeps its current state. */ }
      } else await enter();
    },
  };
}
