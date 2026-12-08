# Styles

`src/styles.css` is only an ordered list of `@import`s. Vite inlines them into one bundle, so splitting costs no requests.

## Theme tokens

`theme.css` holds every shared value: palette (including the `danger-*` incorrect-answer colours, the backdrop `--scrim` and a `prefers-contrast: more` variant), font stacks, type sizes, line heights, spacing, radii, shadows, stacking order and easing. Numbered tokens carry their pixel value at the default root size (`--text-14` is 0.875rem, `--space-12` is 0.75rem, `--radius-8` is 8px), so search for the pixel value you see in a design. Spacing and type are rem-based and follow the reader's font-size setting; radii are px.

Use a token whenever one matches. Keep a literal only for a one-off value with its own reason (a `clamp()` display size, a single translucent tint), and add a token once a value repeats.

## Cascade order

1. `@pierre/words/styles.css` in `layer(words)`, then `layers.css`, which fixes the layer order: `ui-sdk`, `reset`, `base`, `landing`, `workspace`, `components`, `responsive`, then `fonts.css` and `theme.css`.
2. `core/*.css`: one file per layer, each wrapped in `@layer <name> { … }`. Layered rules always lose to unlayered ones.
3. `features/*.css`: unlayered feature rules. **Import order is cascade order.** Equal-specificity rules in different files that can match the same element resolve by file order, so several files depend on coming after another:
   - `workspace-actions` before `breadcrumbs` and `dialogs` (conversation map header, tools and zoom buttons);
   - `knowledge-bases` before `dialogs` (Help dialog header and its close button);
   - `sidebar` before `workspace-chrome` before `sidebar-rail` and `landing` (`.learning-content` sizing, the mobile trigger, `.workspace-header > .workspace-actions`, `.learning-content .landing-header`);
   - `roadmaps` before `landing` (`.roadmap-entry h2` inside `.landing-discovery`).

New rules belong in the feature file that owns the component. Prefer raising specificity or scoping a selector over relying on import order.
