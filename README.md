# LLM API Playground

TUI-based playground with modular provider API formats for OpenAI, Google Gemini, and Anthropic.

The interface follows the OpenCode terminal layout: a chat transcript with
per-turn timing and token stats, a right sidebar with Context/Providers/
Run settings/Tools sections, a prompt composer at the bottom, and a
`ctrl+p` command palette. Provider YAML files live in
`~/.local/share/ai-studio/` (seeded with defaults on first run).

## Features

- **Transcript chat** - Messages with `role · model · duration · tok/s` metadata, inline tool calls and attachments
- **Modular provider API formats** - Provider files live in `~/.local/share/ai-studio/` (seeded with defaults on first run)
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
| `Tab` | Cycle panes (sidebar / transcript / composer) |
| `1-9` | Switch API provider (file-name order) |
| `i` | Focus the prompt composer |
| `s` | Edit system instructions |
| `Esc` | Exit input mode / close overlay / cancel in-flight request |
| `Enter` | Send message (composer) / activate sidebar row / edit or toggle value |
| `Ctrl+J` | New line in the composer |
| `d` | Delete last message / selected tool |
| `↑/↓` | Scroll transcript / navigate sidebar / scroll overlay |
| `←/→` | Adjust parameter / toggle switch (Shift: bigger steps) |
| `Ctrl+P` | Command palette (every action, incl. Get code and base URL) |
| `Ctrl+A` | Attach file |
| `Ctrl+E` | Export playground |
| `Ctrl+L` | Load playground |
| `Ctrl+T` | Add tool (name, description, parameters) |
| `Ctrl+R` | Reply to a tool call with a result (continues the turn) |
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

Credentials are stored in `~/.local/share/ai-studio/credentials.json` with file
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

On first run the bundled provider files are written to `~/.local/share/ai-studio/`
(`$XDG_DATA_HOME` is honoured if set). From then on that directory is the source
of truth, so the binary can be run from anywhere.

## Base URL

The `base_url:` in a provider file is only the default. The request builder appends
the provider's `endpoint:` path to it. Open **Edit base URL** from the command
palette (`ctrl+p`):

- `Enter` opens the base URL for editing. The line below shows the full request URL with `${model}` expanded, as it will be sent.
- `Enter` or `Esc` applies it (Esc discards it if invalid). It must start with `http://` or `https://`; an empty value goes back to the default.
- The edit applies immediately and is remembered for that provider for the rest of the session, including across provider switches. Exports record it too.
- `Ctrl+S` writes the base URL into the provider file so it survives restarts. Only the `base_url:` line is touched, so comments, formatting, and `endpoint:` are kept.

## Adding a Custom API

Create `~/.local/share/ai-studio/myapi.yaml`:

```yaml
name: myapi
base_url: https://api.example.com
endpoint: /chat
method: POST

headers:
  Authorization: "Bearer ${MY_API_KEY}"

message_format:
  role_field: role
  content_field: content
  roles:
    user: user
    assistant: assistant

response:
  content_path: choices[0].message.content
```

The `providers/` directory in this repo is only the seed source that gets embedded
in the binary. Editing it does not affect a copy that has already been seeded;
edit the files under `~/.local/share/ai-studio/` instead.

Custom providers are driven by their config, not by hard-coded handling: the
`body:` template (with `${model}`, `${messages}`, `${system}`, `${tools}`,
`${temperature}`… placeholders), `tools_format.tool_structure`,
`attachments.content_structure`, and the `response.content_path` /
`tool_calls_path` / `finish_reason_path` / `usage_path` fields all determine how
requests are built and responses parsed.
