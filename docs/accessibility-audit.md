# Accessibility audit — browser and GPUI desktop

## November 30, 2026 — classification and Video Map

The follow-up audit covered the owner and LAN guest workspaces in Chrome and the native owner on macOS, using generated clips and temporary project settings. The browser target was [WCAG 2.2 Level AA](https://www.w3.org/TR/WCAG22/). Native checks followed [WCAG2ICT](https://www.w3.org/TR/wcag2ict-22/).

| Workflow | Observed issue and verified change | Criteria |
| --- | --- | --- |
| Enter the workspace | The welcome screen exposed a selected tab pointing to a missing panel. Workspace tabs and the skip link now appear when their destinations exist. Enter on the skip link focuses the panel without changing clips. | 2.1.1, 2.4.1, 4.1.2 |
| Navigate settings | Opening Tag Settings could strand focus on a hidden control. Both browser settings routes and macOS Preferences now focus the destination tab. Escape dismisses the browser Panel sizes dialog and restores focus to its Workspace menu. | 2.1.1, 2.4.3 |
| Classify clips | Navigating between clips and assigning or clearing labels could drop browser focus. Those controls now retain focus. Native panes identify their dimension and expose distinct focus, visibility and clear actions. | 1.3.1, 2.4.3, 2.4.6, 4.1.2 |
| Use shortcuts | Browser owners and guests can disable character-only tag shortcuts for their own tab in Preferences. Modified shortcuts and tag buttons continue to work. Range controls identify the actual Command or Ctrl shortcuts for Mark In and Mark Out. | 2.1.4, 2.4.6 |
| Use Video Map | Visible graph status and details are included in the browser node names. Selecting a clip and choosing its labels in the inspector also supports keyboard and single-pointer classification. | 2.1.1, 2.5.3, 2.5.7 |
| Edit names and search | A compact label retains its full accessible name and visible shortcut. A 513-byte draft stays editable, with the length error exposed via the browser field description and native field and alert. Media search links parser errors to its input. Suggestion and option lists carry their field's localized name. | 1.3.1, 3.3.1, 3.3.3, 4.1.2, 4.1.3 |

Chrome 158 and axe-core 4.14.1 reported zero A/AA violations in the 16-state matrix covering the welcome screen, Preferences, owner and guest classification and Video Map, and owner Tag Settings validation. The matrix used 1280 × 850 in light mode and 320 × 850 in dark mode with text-spacing overrides. The sampled panels had no horizontal overflow. All 293 measured pointer targets met the size or spacing check. The lowest measured contrast among 148 rendered text samples was 5.29:1. Additional checks exercised invalid search, language options, range controls, Panel sizes, LAN collaboration and video processing options.

Keyboard checks covered the skip link, Settings menus, modal dismissal, split panes, focus advance, repeat-to-clear, clip navigation and assigning labels without dragging. In English and Simplified Chinese we tested an unbroken 512-byte ASCII name and a 512-byte mixed CJK/ASCII name, added one byte, and corrected the draft. The macOS app was exercised at normal and minimum window width. Its accessibility tree exposed focus, checked states, named panes and the over-limit field.

A follow-up check of **Hide unlabeled videos** verified Space activation, retained checkbox focus, and the empty status in Chrome. At 320 CSS pixels in Simplified Chinese, with text-spacing overrides, all header controls and the empty status fit with zero horizontal page overflow. Axe-core 4.14.1 reported zero violations in the empty and partially labeled map states. The Boolean search field announced invalid syntax and retained the last valid graph. The invalid-query and no-match states also had zero axe violations. In dark Chrome at 320 CSS pixels with text-spacing overrides, the page, search form and panel had no horizontal overflow.

The expanded autocomplete list passed axe checks in both owner and guest Chrome sessions. Keyboard and pointer checks covered choosing a qualifier and its value, dismissing the list with Escape, and explicitly submitting the completed draft. A nested Chinese label containing an emoji and quotation marks completed at the cursor and preserved the following clause. At 320 CSS pixels with text-spacing overrides, both the popup and the page had zero horizontal overflow.

These results cover the sampled workflows. Full VoiceOver speech, Windows Narrator, Safari, Firefox and the accessibility of imported media remain unverified. The earlier audit below records additional product limitations.

## November 16, 2026 — workspace baseline

Audit date: 2026-11-16. Target: [WCAG 2.2 Level AA](https://www.w3.org/TR/WCAG22/), with [WCAG2ICT guidance](https://www.w3.org/TR/wcag2ict-22/) applied to the native desktop interface. WCAG2ICT is informative guidance for non-web software, not a separate certification.

This records a bounded implementation audit and observed fixes. It is **not a complete conformance claim**. Automated checks, source inspection, and visual keyboard testing cover different parts of the requirements; the outstanding checks below remain necessary.

## Scope and method

- Browser owner workspace: Tag Settings, Preview, Video Map, Preferences, and nested tag-deletion confirmation. Guest permissions remain unchanged and do not expose Tag Settings.
- Native GPUI workspace on macOS: the same three pages, Preferences, keyboard navigation, and UI scale at 100% and 200%. The optional legacy egui view is outside this audit.
- Temporary local sports-meeting project: 18 videos, nested Day/Sport folders, long folder names, repeated basenames, two dimensions, and labels with shortcuts. No real project or source media was changed by the verification.
- Light/dark theme inspection, numeric contrast checks, axe-core 4.14.0 WCAG A/AA rules, accessibility-tree inspection, and manual keyboard/pointer checks.
- Applied the modern-web-guidance accessibility and CSS layout guides. No external scripts, audit libraries, or fonts were added to the shipped application; axe was used only in the temporary development browser session.

## Findings and fixes

| Area | Relevant criteria | Change and verification |
| --- | --- | --- |
| Text and control contrast | 1.4.3, 1.4.11 | One shared light/dark palette drives browser CSS, Ant Design, and GPUI. Normal text pairs are checked against 4.5:1; control boundaries, graph edges, timeline indicators, and focus rings against 3:1. Native focus tests account for GPUI's 50% opacity blend. |
| Selected states | 1.4.1, 4.1.2 | Selected labels and choices have checkmarks, borders/underlines, and pressed/selected state in addition to color. |
| Enlarged layouts | 1.4.4, 1.4.10 | Native UI scale changes text, controls, thumbnails, filmstrip widths/virtualization, and timeline geometry together. Enlarged/narrow workspaces stack and scroll. Dialog bodies scroll while their heading and dismissal controls remain available. Browser pages reflow at 320 CSS pixels without page-wide horizontal overflow. |
| Text spacing | 1.4.12 | Browser Tag Settings remains usable at 320 CSS pixels with line-height 1.5, paragraph spacing 2em, letter spacing .12em, and word spacing .16em. This is a tested representative page, not an assertion about every state. |
| Workspace navigation | 2.1.1, 2.4.1, 2.4.2, 2.4.3 | Tag Settings → Preview → Video Map uses a roving tab stop with arrow/Home/End navigation. Browser skip link targets the active panel and page titles identify the workspace/project. Tab switching retains drafts and disables hidden Preview shortcuts. |
| Keyboard focus | 2.4.7, 2.4.11 | Visible focus styles, modal focus containment/restoration, and hidden-background isolation. Newly keyboard-focused native controls scroll into view without forcing later manual scrolling back. Map nodes reveal themselves at a readable zoom when focused. |
| Drag alternatives | 2.5.7 | Map direction buttons and arrow keys complement dragging; zoom, Fit, and Reset remain in the canvas. Panel-size controls complement splitter dragging. Browser dividers also support arrows, Shift, Home, and End. |
| Pointer cancellation | 2.5.2 | Native preview and media activation use release/click rather than committing on pointer-down. Map gestures cancel when hidden. |
| Targets and scrolling | 2.5.8 | Compact actionable controls have at least 24 CSS-pixel targets or an equivalent larger control. Native controls scale with the UI. In stacked map layouts, ordinary wheel input scrolls the page; Shift+wheel continues to pan the map. |
| Names and structure | 1.3.1, 2.4.6, 3.3.2, 4.1.2 | Form labels, input names, icon-button names, expanded/pressed state, map-node names, dialog roles, and group semantics are explicit. Browser media-container ARIA warning was resolved by adding a valid group role. |
| Editing errors and deletion | 3.3.1, 3.3.3, 3.3.4 | Tag fields associate validation errors with inputs; rule-revision guards reject stale retained drafts and deletion confirmations atomically. Rejection/cancellation preserves the draft. Existing guarded controller persistence remains authoritative. |
| Status messages | 4.1.3 | Native status and error messages expose polite status/assertive alert semantics. Browser status regions remain available. Speech announcement quality still needs assistive-technology testing. |

The single-letter label shortcuts can be remapped with modifiers and are scoped to the active dimension. App commands use Ctrl/Command. No new timeout, flashing animation, orientation restriction, motion-only control, or authentication puzzle was introduced. These observations are not substitutes for checking every applicable success criterion.

## Recorded checks

- Frontend build/type checking and the 199-test frontend suite passed; the suite completed in approximately 1.6 seconds. Contrast coverage is two theme cases, with existing interaction regressions extended for the changed behavior.
- Rust default-feature build, production-target Clippy, formatting, and the optional `native-gui` compile check passed. No full Rust/media/hardware suite or hosted CI result is claimed for this UI-only audit.
- Browser axe runs found zero reported violations on Preview, Tag Settings, and Video Map. Some color checks required manual review; rendered-text sampling in light and dark themes found no below-threshold pairs among the sampled visible text. The final targeted ARIA scan reported zero violations and zero incomplete results.
- Browser keyboard checks covered tab arrows/Home/End, draft retention, deletion cancellation, modal background isolation, graph Enter/Space activation, directional pan buttons, Fit followed by keyboard node reveal, and forced-colors selection visibility.
- Browser responsive checks covered 320 CSS-pixel layouts and the text-spacing override above. These reflow checks do not constitute testing every browser's built-in zoom implementation.
- Native visual checks covered compact tree spacing; adjacent Edit / + Label actions; aligned UI scale, Appearance, and Language rows; enlarged preview/transport/timeline and filmstrip geometry; keyboard dialog scrolling; and ordinary wheel scrolling across the stacked map.
- The standalone vendored GPUI test harness could not compile because its upstream test dependencies/font fixtures are absent and its test-only platform code uses a newer Rust feature. The application build is unaffected. The focus-scrolling behavior was verified in the running app instead; no new CI job or upstream test dependencies were added.

## Remaining verification and limitations

1. Full VoiceOver speech/navigation and Windows Narrator testing have not been performed. Native accessibility-tree roles and visible focus were inspected on macOS; this does not prove equivalent speech output or Windows behavior.
2. Safari, Firefox, Windows high-contrast mode, touch input, and every dialog/error/empty-state combination need additional manual coverage. Browser forced-colors emulation is not a substitute for those environments.
3. Imported media may require captions, transcripts, and audio descriptions under the applicable 1.2 criteria. This app does not currently provide a complete caption/audio-description authoring or playback workflow. This audit cannot claim those content requirements are satisfied.
4. The graph is inherently two-dimensional. Its pan/zoom alternatives and readable keyboard focus were checked; screen-reader usability of large graphs still needs end-to-end evaluation.
5. Complete conformance requires all applicable A and AA criteria over the complete product and its content, not only the changed controls or a passing axe report.

## Repeating the manual checks

1. Open a temporary project with nested folders, long names, and multiple dimensions. Check light and dark themes.
2. Navigate all three workspace tabs with the keyboard, edit a draft, switch pages, and return. Open/cancel deletion and check focus restoration.
3. In native Preferences, switch to 200%. Tab through controls below the initial viewport, scroll manually, and verify that a subsequent keyboard focus change reveals its target. Check Preview transport, the directory tree, and next/previous filmstrip selection.
4. At 320 CSS pixels in the browser, inspect all pages and apply the WCAG text-spacing overrides. Check that inputs and actions remain reachable without page-wide horizontal scrolling.
5. On Video Map, use Fit, then keyboard-focus a node. Verify its text is readable and not covered by floating controls. Use arrow keys/buttons and drag; in a stacked layout, confirm normal wheel input scrolls the page and Shift+wheel pans.
6. Resize panels using the Panel sizes dialog and browser keyboard dividers. Inspect accessible names and selected/expanded states with each target platform's assistive technology.
