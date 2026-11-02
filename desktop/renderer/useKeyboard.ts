import { useEffect } from "react";
import type { AppState } from "../shared/protocol";
import type { Send } from "./useBackend";
import { keyboardAction } from "./keyboard";

export function useKeyboard(
  state: AppState | null,
  dialogOpen: boolean,
  send: Send,
) {
  useEffect(() => {
    const listener = (event: KeyboardEvent) => {
      if (!state) return;
      const target = event.target instanceof HTMLElement ? event.target : null;
      const timeline = target?.dataset.timeline === "true";
      const textFocus = Boolean(
        target?.closest(
          '[role="separator"], .ant-splitter-bar, summary, textarea, select, [contenteditable="true"], .ant-select, [role="dialog"], [role="menu"]',
        ) ||
          (target instanceof HTMLInputElement && !timeline),
      );
      const action = keyboardAction(event, {
        blocked: dialogOpen || textFocus,
        timeline,
        button:
          Boolean(target?.closest('button, [role="button"]')) &&
          !Boolean(target?.closest(".media-row")),
        video:
          state.items.find((item) => item.index === state.selected)
            ?.mediaType === "video",
        playing: state.preview.playing,
        shortcuts: new Set(
          state.rules.flatMap((rule) => (rule.shortcut ? [rule.shortcut] : [])),
        ),
      });
      if (!action) return;
      event.preventDefault();
      if (action.command) void send(action.command);
    };
    window.addEventListener("keydown", listener);
    return () => window.removeEventListener("keydown", listener);
  }, [state, dialogOpen, send]);
}
