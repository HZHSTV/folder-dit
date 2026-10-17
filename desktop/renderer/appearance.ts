import type { AppearanceMode } from "../shared/protocol";

export type ColorScheme = "light" | "dark";

export function resolveAppearance(
  mode: AppearanceMode,
  systemDark: boolean,
): ColorScheme {
  return mode === "auto" ? (systemDark ? "dark" : "light") : mode;
}

type ColorSchemeQuery = Pick<
  MediaQueryList,
  "matches" | "addEventListener" | "removeEventListener"
>;

/** React subscribes only while mounted; system changes never overwrite the saved mode. */
export function createSystemAppearanceStore(
  query: ColorSchemeQuery | undefined,
) {
  return {
    getSnapshot: () => query?.matches ?? false,
    subscribe(listener: () => void) {
      query?.addEventListener("change", listener);
      return () => query?.removeEventListener("change", listener);
    },
  };
}
