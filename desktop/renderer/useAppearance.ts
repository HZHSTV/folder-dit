import { useLayoutEffect, useMemo, useSyncExternalStore } from "react";
import type { ThemeConfig } from "antd";
import type { AppearanceMode } from "../shared/protocol";
import { createSystemAppearanceStore, resolveAppearance } from "./appearance";
import { appearanceTheme } from "./appearanceTheme";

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
  return useMemo(() => appearanceTheme(resolved), [resolved]);
}
