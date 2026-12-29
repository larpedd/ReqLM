	# OpenCode-style UI overhaul — design

Date: 2026-12-29

## Intent

Make `ai-studio` read as a terminal twin of the OpenCode TUI (the user's design
reference screenshot): a chat transcript as the main surface, a compact right
sidebar with `▼` sections and right-aligned statuses, a bordered composer at the
bottom with an agent/model line beneath it, and a one-line footer showing
`cwd:branch` and token stats. AI Studio's playground content (run settings,
tools, thinking level, prompts) lives inside that design language — the layout
does not copy the AI Studio web page.

## Goals

- Transcript-first chat UI with per-turn metadata lines
  (`assistant · gpt-4o · 3.2s · 42.1 tok/s`), tool calls and attachments shown
  inline as dim/green rows.
- Right sidebar (~38 cols): session title, `Context` (token estimate, % used),
  `Providers` (loaded provider API formats with `Connected`/`No key` status from the
  env vars their headers reference), `Run settings` (model + parameters,
  system instructions row), `Tools` (structured outputs, function calling with
  per-tool rows, and the Google-only switches: code execution, grounding with
  Google Search, URL context).
- Composer: bordered box with placeholder, chips row (attach, active tools,
  run hint) and the `chat · model · provider` line styled like the reference.
- Footer: `~/dir:branch` at both edges, `~N tokens (P%) · ctrl+p commands` or
  a transient status in the middle.
- Command palette (`ctrl+p`) covering every action, so the old tab bar can go.
- Palette sampled from the reference: bg `#101010`, panel `#1a1a1a`, border
  `#2e2e2e`, text `#d4d4d4`, strong `#ececec`, muted `#8a8a8a`, faint `#5e5e5e`,
  blue `#6f97de` (role labels), orange `#d19a66` (model names), green
  `#98c379` (code), red `#e06c75` (errors), selection `#232323`.

## Non-goals

- No streaming responses (the HTTP layer returns whole responses today; the
  transcript renders completed turns plus a live `thinking… Ns` row).
- No pixel-mimicry of the AI Studio web page (glows, image collage, rounded
  glass); no new HTTP features.

## Approaches

1. **Re-skin the existing ratatui app in OpenCode's design language** — keep
   request logic, provider API formats, dialogs and tests; rewrite the draw layer and the
   key model. *Chosen:* the app already does everything needed; only the
   presentation is wrong.
2. ASCII-box mimicry of the AI Studio web layout — rejected: fakes a web page
   in a terminal, which is exactly what the reference avoids.
3. Rebuild on another TUI framework — rejected: no functional gain, large
   rewrite of working code.

## Behavior decisions (my calls, user approved the overall direction)

- The tab bar (Chat/Tools/Params/Config) is replaced by panes + overlays:
  Chat → transcript+composer, Params/Run settings → sidebar rows (←/→ adjust,
  same math as today), Tools → sidebar `Tools` section + add-tool overlay,
  Config → `Get code` (request preview), `Edit base URL` and
  `View provider API format` overlays.
- `Tab` cycles focus (sidebar → transcript → composer). `1-9`, `q`, `i`, `s`,
  `d`, `ctrl+a/e/l/t` keep their meanings.
- `Enter` in the composer sends; `ctrl+j` inserts a newline (today Enter
  inserted a newline and sending required Esc+Enter — README updated).
- Errors render as a red turn at the end of the transcript (not part of
  `messages`, so they are never sent to the API); transient status text moves
  to the footer center.
- Google-only tool switches add real request fields
  (`google_search`/`url_context`/`code_execution` in `tools`) for the google
  provider API format and show `n/a` for other providers.
- Sidebar sections collapse with `Enter` on their header (the `▼` is honest).
- Token count is an estimate (chars/4) shown live; `% used` is against a
  128K window and labelled as an estimate.

## What stays

All request building/parsing, provider API format loading and seeding, base URL
override + `ctrl+s` write-back semantics, playground export/load (new fields
are `#[serde(default)]`), file dialog, export dialog, and the test suite.

## Implementation plan

1. Theme module with the palette above.
2. App state: `focus`, `overlay`, sidebar row model + selection, palette,
   request timing/usage, `Playground` tool switches, per-message timing/tokens.
3. Draw layer: transcript, sidebar, composer, footer, overlays (palette,
   get-code, provider API format, base URL, system prompt, add tool, schema).
4. Key model rework on the overlay/focus split; extract `send_message`.
5. Google tool switches in `build_request`; usage extraction via a small
   JSON-path helper.
6. `cargo build`, `cargo test`, then a tmux capture of the running TUI against
   the reference for a visual check.
