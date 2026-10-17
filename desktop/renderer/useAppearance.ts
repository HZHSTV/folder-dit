import { useLayoutEffect, useMemo, useSyncExternalStore } from "react";
import { theme, type ThemeConfig } from "antd";
import type { AppearanceMode } from "../shared/protocol";
import { createSystemAppearanceStore, resolveAppearance } from "./appearance";

const system = createSystemAppearanceStore(
  typeof window !== "undefined" && typeof window.matchMedia === "function"
    ? window.matchMedia("(prefers-color-scheme: dark)")
    : undefined,
);

export function useAppearance(mode: AppearanceMode): ThemeConfig {
  const systemDark = useSyncExternalStore(
    system.subscribe,
    system.getSnapshot,
    () => false,
  );
  const resolved = resolveAppearance(mode, systemDark);
  useLayoutEffect(() => {
    document.documentElement.dataset.theme = resolved;
    document.documentElement.style.colorScheme = resolved;
  }, [resolved]);
  return useMemo(
    () => ({
      algorithm:
        resolved === "dark" ? theme.darkAlgorithm : theme.defaultAlgorithm,
      token: {
        colorPrimary: resolved === "dark" ? "#5b9dff" : "#2563eb",
        colorBgBase: resolved === "dark" ? "#111318" : "#ffffff",
        borderRadius: 7,
        fontFamily: '-apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif',
        fontSize: 13,
      },
    }),
    [resolved],
  );
}
