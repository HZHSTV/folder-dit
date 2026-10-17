import { useCallback, useEffect, useRef, useState } from "react";
import type { AppState, Command, ImageEvent } from "../shared/protocol";

export type Send = (command: Command) => Promise<void>;
export type Run = (action: () => Promise<void>) => Promise<void>;

export function useBackend() {
  const [state, setState] = useState<AppState | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [preview, setPreview] = useState<ImageEvent | null>(null);
  const [thumbnails, setThumbnails] = useState<Map<number, string | null>>(
    new Map(),
  );
  const generation = useRef<number | null>(null);
  const queued = useRef(new Set<number>());
  const requested = useRef(new Set<number>());
  const inFlight = useRef(new Set<number>());
  const failures = useRef(new Map<number, number>());
  const flushing = useRef<number | null>(null);
  const batchTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  const run = useCallback<Run>(async (action) => {
    try {
      await action();
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : String(failure));
    }
  }, []);
  const send = useCallback<Send>(
    (command) => run(() => window.folder.command(command)),
    [run],
  );

  useEffect(() => {
    if (!window.folder) {
      setError(
        "本地连接不可用。请启动 Folder DIT 并使用自动打开的浏览器页面。",
      );
      return;
    }
    let mounted = true;
    let receivedState = false;
    const receiveState = (next: AppState) => {
      if (!mounted) return;
      if (generation.current !== next.projectGeneration) {
        generation.current = next.projectGeneration;
        queued.current.clear();
        requested.current.clear();
        inFlight.current.clear();
        failures.current.clear();
        flushing.current = null;
        if (batchTimer.current) clearTimeout(batchTimer.current);
        batchTimer.current = null;
        setThumbnails(new Map());
        setPreview(null);
      }
      setState(next);
    };
    const offState = window.folder.onState((next) => {
      receivedState = true;
      receiveState(next);
    });
    const offImage = window.folder.onImage((event) => {
      if (event.projectGeneration !== generation.current) return;
      if (event.target === "preview") setPreview(event);
      else
        setThumbnails((previous) =>
          new Map(previous).set(event.index, event.dataUrl),
        );
    });
    const offError = window.folder.onError(setError);
    void window.folder
      .getState()
      .then((initial) => {
        if (initial && !receivedState) receiveState(initial);
      })
      .catch((failure: unknown) => {
        if (mounted)
          setError(
            failure instanceof Error ? failure.message : String(failure),
          );
      });
    return () => {
      mounted = false;
      offState();
      offImage();
      offError();
      if (batchTimer.current) clearTimeout(batchTimer.current);
    };
  }, []);

  const requestThumbnail = useCallback((index: number) => {
    if (requested.current.has(index) || inFlight.current.has(index)) return;
    queued.current.add(index);
    const scope = generation.current;
    if (scope === null || batchTimer.current || flushing.current === scope)
      return;
    batchTimer.current = setTimeout(() => {
      batchTimer.current = null;
      flushing.current = scope;
      void (async () => {
        while (generation.current === scope && queued.current.size) {
          const indices = [...queued.current].slice(0, 128);
          for (const entry of indices) {
            queued.current.delete(entry);
            inFlight.current.add(entry);
          }
          try {
            await window.folder.command({ type: "thumbnails", indices });
            if (generation.current !== scope) return;
            for (const entry of indices) {
              requested.current.add(entry);
              inFlight.current.delete(entry);
              failures.current.delete(entry);
            }
          } catch (failure) {
            if (generation.current !== scope) return;
            setError(
              failure instanceof Error ? failure.message : String(failure),
            );
            for (const entry of indices) {
              inFlight.current.delete(entry);
              const attempts = (failures.current.get(entry) ?? 0) + 1;
              failures.current.set(entry, attempts);
              if (attempts < 2) queued.current.add(entry);
            }
          }
        }
      })().finally(() => {
        if (flushing.current === scope) flushing.current = null;
      });
    }, 50);
  }, []);

  return {
    state,
    error,
    clearError: () => setError(null),
    preview,
    thumbnails,
    send,
    run,
    requestThumbnail,
  };
}
