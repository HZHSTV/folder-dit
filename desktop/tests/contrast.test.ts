import assert from "node:assert/strict";
import { test } from "node:test";
import { theme } from "antd";
import colors from "../shared/colors.json";
import { appearanceTheme } from "../renderer/appearanceTheme";

// WCAG 2.2 relative luminance: compare unrounded ratios, not rendered font edges.
function luminance(hex: string) {
  assert.match(hex, /^#[\da-f]{6}$/i);
  const rgb = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255)
    .map((v) => v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
  return rgb[0]! * 0.2126 + rgb[1]! * 0.7152 + rgb[2]! * 0.0722;
}

function contrast(fg: string, bg: string, minimum: number, label: string) {
  const [low, high] = [luminance(fg), luminance(bg)].sort((a, b) => a - b);
  const ratio = (high! + 0.05) / (low! + 0.05);
  assert.ok(ratio >= minimum, `${label}: ${fg} on ${bg} is ${ratio.toFixed(3)}:1, needs ${minimum}:1`);
}

function halfOpacity(fg: string, bg: string) {
  return "#" + [1, 3, 5].map((i) => Math.round((parseInt(fg.slice(i, i + 2), 16) + parseInt(bg.slice(i, i + 2), 16)) / 2).toString(16).padStart(2, "0")).join("");
}

for (const mode of ["light", "dark"] as const) {
  test(`${mode} native/browser text, controls and selected states meet AA contrast`, () => {
    const c = colors[mode];
    const surfaces = [c.surface, c["surface-app"], c["surface-toolbar"], c["surface-preview"],
      c["surface-status"], c["surface-directory"], c["surface-hover"], c["surface-selected"],
      c["rule-selected"], c["rule-hover"], c["welcome-start"], c["welcome-middle"], c["welcome-end"]];
    for (const bg of surfaces) {
      for (const fg of [c.text, c["text-secondary"], c["text-muted"], c["text-subtle"]]) {
        contrast(fg, bg, 4.5, "normal and secondary text");
      }
      // GPUI Kit paints its outer focus band at 50% alpha.
      contrast(halfOpacity(c.focus, bg), bg, 3, "rendered native focus ring");
      for (const fg of [c.focus, c["border-strong"], c.graphic]) {
        contrast(fg, bg, 3, "focus, control boundaries and map connections");
      }
    }
    for (const bg of [c.primary, c["primary-hover"], c["primary-active"]]) {
      contrast(c["primary-text"], bg, 4.5, "primary/selected button text");
      contrast(bg, c.surface, 3, "selected control fill");
    }
    for (const bg of [c.danger, c["danger-hover"]]) contrast(c["danger-text"], bg, 4.5, "danger button");
    for (const fg of [c.success, c.inactive, c.error, c["buffer-text"]]) contrast(fg, c.surface, 4.5, "status text");
    contrast(c.accent, c["surface-selected"], 4.5, "selected tab label");
    contrast(c["stage-text"], c["stage-background"], 4.5, "preview placeholder");
    contrast(c["stage-icon"], c["stage-background"], 3, "preview icon");
    contrast(c["thumbnail-icon"], c["thumbnail-background"], 3, "media icon");
    for (const fg of [c["timeline-buffer"], c["timeline-marker"], c["timeline-playhead"]]) {
      for (const bg of [c["timeline-surface"], c["timeline-base"], c["timeline-range"], c["timeline-buffer-rail"]]) {
        contrast(fg, bg, 3, "timeline indicator");
      }
    }
    contrast(c["timeline-range"], c["timeline-surface"], 3, "range band");

    // Check resolved library colors as well as our seed values. Dark algorithms
    // and hover/active aliases must not silently lower contrast again.
    const config = appearanceTheme(mode);
    const token = theme.getDesignToken(config);
    for (const status of ["Error", "Success", "Warning", "Info"] as const) {
      contrast(token[`color${status}Text`], token[`color${status}Bg`], 4.5, `${status} message`);
      contrast(token[`color${status}`], token[`color${status}Bg`], 3, `${status} icon`);
      contrast(token.colorText, token[`color${status}Bg`], 4.5, `${status} description`);
    }
    for (const bg of [token.colorBgContainer, token.colorBgElevated, token.controlItemBgActive]) {
      for (const fg of [token.colorText, token.colorTextSecondary, token.colorTextPlaceholder]) {
        contrast(fg, bg, 4.5, "Ant Design text / placeholder");
      }
      contrast(token.controlOutline, bg, 3, "Ant Design focus");
      contrast(token.colorBorder, bg, 3, "Ant Design input border");
    }
    for (const bg of [token.colorPrimary, token.colorPrimaryHover, token.colorPrimaryActive]) {
      contrast(config.components!.Button!.primaryColor!, bg, 4.5, "Ant Design primary button");
      contrast(config.components!.Checkbox!.colorWhite!, bg, 3, "checkbox check");
      contrast(config.components!.Switch!.handleBg!, bg, 3, "switch thumb");
    }
  });
}
