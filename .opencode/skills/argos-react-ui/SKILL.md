---
name: argos-react-ui
description: Create, update or review Argos React Native Web UI, layout, styling and accessibility in apps/web-desktop, packages/ui and packages/intel. Excludes the Rust Rune app.
---

# Argos React UI

Use the [React UI guide](../../../docs/wiki/code/react-ui.md), [Intel Web semantics](../../../docs/wiki/code/intel-web.md) and [agent workflow](../../../docs/wiki/code/agent-workflow.md). Preserve Intel Web composition, routes, typography and product scope.

- **Design.** Choose the layout, density and nearest shared primitive. Apply the [Glass Canvas theme](../../../docs/design/matte-canvas/theme.md) (deep-space `#060709` backdrop with layered smoked/frosted glass across primary cards, chrome, controls and floating overlays, crisp static liquid-metal rim highlights, opaque reduced-transparency fallbacks, warm molten-gold and cyan accents, fractured crescent-moon textures on committing/brand actions, and calm hairline-grouped glass layouts) and the [interaction-state contract](../../../docs/design/matte-canvas/interaction-state.md). Keep resolved rows and scroll position during refresh. Use localized pending and retry states, reduced-motion alternatives and opaque cursors for continuous lists.
- **Implement.** Use React Native primitives and `@argos/ui`. Keep feature composition in `@argos/intel` and browser code in the app. Load `argos-react-patterns` for component APIs, remote state or render performance. Keep Compiler and Hooks lint enabled. Use [ForceCanvas and its accessible list twin](../../../docs/wiki/code/react-ui.md#canvas-visualizations) for topology.
- **Verify.** Cover affected wide/narrow, keyboard/focus, accessibility and loading/empty/error states in the compiled build. Use repo Playwright fixtures. For authorized local browser runs, `ARGOS_WEB_TEST_DEV=1` isolates test output and locks from the user's frontend.
- **Review.** Run affected Web builds, compiler and Playwright checks, and capture generation in GitHub Actions during pass two. Inspect affected Playwright captures before reporting visual approval. Report findings with file and line references on the open Nightly PR. After it merges, record evidence against the exact promotion candidate for the dev review. [Nightly merge and dev promotion](../../../docs/wiki/code/ci.md#nightly-merge-and-dev-promotion) · [Additional captures](../../../docs/wiki/code/native-verification.md#dispatchable-ui-visual-review)

The [React UI design baseline](../../../docs/wiki/code/react-ui.md) records upstream design provenance.
