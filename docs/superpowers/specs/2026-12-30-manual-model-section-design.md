# Manual model section design

Date: 2026-12-30

## Intent

Make the model ID a visible, directly editable run setting instead of leaving it mixed with provider parameters or limited to a provider's predefined options.

## Goals

- Put a fixed `model` section before `parameters`, `system prompt`, `providers`, and `tools`.
- Show the active model ID beneath the heading.
- Open a single-line editor with Enter or a mouse click on the model value.
- Accept any non-empty model ID supported by the selected provider.
- Apply with Enter and cancel with Esc.

## Non-goals

- Do not make the model section collapsible. The user will specify collapsible sections separately later.
- Do not change the collapse behavior of the existing four sections.
- Do not change provider YAML files, request templates, model storage, or playground serialization.
- Do not add model discovery, dropdowns, or option validation.

## Constraints

Keep the existing OpenCode-style terminal palette, typography, spacing, and overlay pattern. The design read is a compact developer tool for configuring API requests, with ENERGY 1, RHYTHM 1, and MOTION 1. The existing selection highlight supplies the visible focus state, and the existing text cursor supplies the editor focus state. No new visual assets or motion are needed.

## Approaches

1. Dedicated model row and editor, while retaining `playground.parameters["model"]` as the stored value. Chosen because manual input stays independent of parameter option validation without changing requests or saved playgrounds.
2. Special-case `model` throughout the generic parameter editor. Rejected because it would retain the coupling this change is meant to remove and spread model exceptions through parameter logic.

## Behavior decisions

- The `model` heading is fixed and is not a selectable row.
- The model value is the first selectable sidebar row. It uses the same current-value fallback as request construction.
- The generic parameters section omits `model` to prevent duplicate editors.
- Leading and trailing whitespace is trimmed on apply. Empty input is rejected with a visible status message, and the editor remains open.
- Esc discards uncommitted edits. Successful edits immediately update the sidebar and subsequent requests.
- Existing provider switching, export, and load behavior remains unchanged.

## Implementation plan

1. Add dedicated model overlay and sidebar row types plus model editor state.
2. Add model begin/commit methods and keyboard/mouse dispatch.
3. Render the fixed heading and value before existing sections, excluding the old parameter row.
4. Add focused tests for ordering, non-collapsible behavior, arbitrary model IDs, empty input, and cancellation.
5. Run formatting, the full test suite, a build, and a terminal UI smoke check.
