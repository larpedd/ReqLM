# ReqLM

A modular playground for trying LLM APIs, inspired by Postman.

The interface includes a chat transcript, provider and run settings, a prompt
composer, and a `ctrl+p` command palette. Provider YAML files live in
`~/.local/share/reqlm/` and are seeded with defaults on first run.

## Features

- **Transcript chat** - Messages with `role · model · duration · tok/s` metadata, inline tool calls and attachments
- **Modular provider API formats** - Provider files live in `~/.local/share/reqlm/` (seeded with defaults on first run)
- **Run settings sidebar** - Fixed model section with manual model ID entry, parameters (`←/→`), system instructions, tool switches (structured outputs, function calling, and Google's code execution / grounding / URL context)
- **Editable endpoints** - Edit the base URL from the command palette; keep it for the session or write it back to the file
- **Function calling** - Define tools inline (`ctrl+t`), then reply to tool calls with a result (`ctrl+r`) to complete the round-trip
- **File attachments** - Images (all providers), PDFs (Anthropic), audio (OpenAI, Google), video (Google) (Ctrl+A)
- **Structured output** - JSON schema from the Tools switch (Ctrl+S)
- **Streaming** - Tokens render as they arrive for OpenAI, Anthropic, and Google (SSE). Custom providers use a one-shot request.
- **Robust requests** - 120s timeout, automatic retry on 429/5xx, and `Esc` to cancel an in-flight request (streaming or one-shot)
- **Custom API formats** - Custom providers honor their `body:`, `tools_format:`, `attachments:`, and `response:` templates, not just the built-in three
- **Exportable sessions** - Save/load playground state, including the endpoint used (Ctrl+E/Ctrl+L)

## Keybindings

| Key | Action |
|-----|--------|
| `q` | Quit |
| `Tab` / `Shift+Tab` | Cycle panes (sidebar / transcript / composer) |
| `1-9` | Switch API provider (file-name order) |
| `i` | Focus the prompt composer |
| `p` | Command palette (same as `Ctrl+P`) |
| `s` | Edit system instructions |
| `u` | Undo the last message deletion / restore a cleared chat |
| `Esc` | Exit input mode / close overlay / cancel in-flight request / clear selection |
| `Enter` | Send message (composer) / activate sidebar row / edit or toggle value |
| `Ctrl+J` or `Alt+Enter` | New line in the composer |
| `Ctrl+Z` / `Ctrl+Y` | Undo / redo in the composer and text overlays |
| `d` | Delete selected message (transcript) / selected tool (sidebar) / last message |
| `↑/↓` | Move transcript selection (auto-scrolls) / navigate sidebar / scroll composer |
| `PageUp` / `PageDown` | Scroll the transcript a page |
| `Home` / `End` | Scroll transcript to top / follow the latest message |
| `←/→` | Adjust parameter / toggle switch (Shift: bigger steps) |
| `Shift+←/→` | Reorder the selected transcript message |
| `Ctrl+P` | Command palette, type to filter (every action, incl. Get code and base URL) |
| `Ctrl+A` | Attach file |
| `Ctrl+E` | Export playground |
| `Ctrl+L` | Load playground |
| `Ctrl+T` | Add tool (name, description, parameters) |
| `Ctrl+R` | Reply to a tool call with a result (continues the turn) |
| `Ctrl+C` | Cancel an in-flight request, or quit when idle |
| `Ctrl+S` | Write edited base URL back to the provider file (Base URL overlay) |
| `Ctrl+S` | Set structured output schema (Schema overlay; empty clears) |
| `Ctrl+K` | Manage API keys (credentials store) |

## Setup

There are two ways to configure API keys:

### Option 1: Credentials Store (Recommended)

Run the app and press `Ctrl+K` to open the credentials manager. Add your API keys:
- `OPENAI_API_KEY` for OpenAI
- `GOOGLE_API_KEY` for Google Gemini
- `ANTHROPIC_API_KEY` for Anthropic

Credentials are stored in `~/.local/share/reqlm/credentials.json` with file
permissions set to owner-only (600 on Unix). They take precedence over environment
variables.

### Option 2: Environment Variables

```bash
# Set API keys
export OPENAI_API_KEY=sk-...
export GOOGLE_API_KEY=...
export ANTHROPIC_API_KEY=sk-ant-...

# Run
cargo run
```

On first run the bundled provider files are written to `~/.local/share/reqlm/`
(`$XDG_DATA_HOME` is honoured if set). From then on that directory is the source
of truth, so the binary can be run from anywhere.

## Base URL

The `base_url:` in a provider file is only the default. The request builder appends
the provider's `endpoint:` path to it. Open **Edit base URL** from the command
palette (`ctrl+p`):

- `Enter` opens the base URL for editing. The line below shows the full request URL with `${model}` expanded, as it will be sent.
- `Enter` or `Esc` applies it (Esc discards it if invalid). It must start with `http://` or `https://`; an empty value goes back to the default.
  In the edit box: `Ctrl+Z` / `Ctrl+Y` undo and redo, bracketed paste inserts text.
- Useful scroll keys in read-only overlays: `↑/↓` or `j`/`k`, `PageUp`/`PageDown`, `Home`/`End`, `g`/`G`.
- The edit applies immediately and is remembered for that provider for the rest of the session, including across provider switches. Exports record it too.
- `Ctrl+S` writes the base URL into the provider file so it survives restarts. Only the `base_url:` line is touched, so comments, formatting, and `endpoint:` are kept.

## Adding a Custom API

Start with `providers/boilerplate.yaml`, a complete commented template. Copy it
to `~/.local/share/reqlm/myapi.yaml` and edit it to match your API. Fresh setups
also seed `boilerplate.yaml` alongside the default providers.

Each `.yaml` file in that directory becomes a selectable provider. Change the
provider name, request URL, credentials, model ID, request body, and response
paths to match your API. The template also includes optional attachment,
function-calling, and structured-output sections.

The `providers/` directory in this repo is only the seed source that gets embedded
in the binary. Editing it does not affect a copy that has already been seeded;
edit the files under `~/.local/share/reqlm/` instead.

Custom providers are driven by their config, not by hard-coded handling: the
`body:` template (with `${model}`, `${messages}`, `${system}`, `${tools}`,
`${temperature}`… placeholders), `tools_format.tool_structure`,
`attachments.content_structure`, and the `response.content_path` /
`tool_calls_path` / `finish_reason_path` / `usage_path` fields all determine how
requests are built and responses parsed.
