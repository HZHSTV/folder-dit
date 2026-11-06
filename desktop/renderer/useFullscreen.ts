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
  void request().then((entered) => {
    if (cancelled) return;
    if (entered) complete();
    else {
      target.addEventListener("pointerup", retry, capture);
      target.addEventListener("keydown", retry, capture);
    }
  });
  return () => { cancelled = true; detach(); };
}

export function useFullscreen(preferFullscreen: boolean | undefined) {
  const [active, setActive] = useState(Boolean(document.fullscreenElement));
  const attempted = useRef(false);
  const pending = useRef(false);
  const supported = Boolean(document.fullscreenEnabled && document.documentElement.requestFullscreen);
  useEffect(() => {
    const changed = () => setActive(Boolean(document.fullscreenElement));
    document.addEventListener("fullscreenchange", changed);
    return () => document.removeEventListener("fullscreenchange", changed);
  }, []);
  async function enter(): Promise<boolean> {
    if (document.fullscreenElement) return true;
    if (pending.current) return false;
    pending.current = true;
    try {
      await document.documentElement.requestFullscreen({ navigationUI: "hide" });
      return true;
    } catch {
      return false;
    } finally { pending.current = false; }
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
