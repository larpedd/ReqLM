# LLM API Playground

TUI-based playground with modular YAML API configs for OpenAI, Google Gemini, and Anthropic.

The interface follows the OpenCode terminal layout: a chat transcript with
per-turn timing and token stats, a right sidebar with Context/Providers/
Run settings/Tools sections, a prompt composer at the bottom, and a
`ctrl+p` command palette. Provider YAML files live in
`~/.local/share/ai-studio/` (seeded with defaults on first run).

## Features

- **Transcript chat** - Messages with `role · model · duration · tok/s` metadata, inline tool calls and attachments
- **Modular API configs** - Provider YAML files live in `~/.local/share/ai-studio/` (seeded with defaults on first run)
- **Run settings sidebar** - Model and parameters (`←/→`), system instructions, tool switches (structured outputs, function calling, and Google's code execution / grounding / URL context)
- **Editable endpoints** - Edit the base URL from the command palette; keep it for the session or write it back to the file
- **Function calling** - Define tools in YAML (`ctrl+t`)
- **File attachments** - Images, videos, audio, documents (Ctrl+A)
- **Structured output** - JSON schema from the Tools switch (Ctrl+S)
- **Exportable sessions** - Save/load playground state, including the endpoint used (Ctrl+E/Ctrl+L)

## Keybindings

| Key | Action |
|-----|--------|
| `q` | Quit |
| `Tab` | Cycle panes (sidebar / transcript / composer) |
| `1-9` | Switch API provider (file-name order) |
| `i` | Focus the prompt composer |
| `s` | Edit system instructions |
| `Esc` | Exit input mode / close overlay |
| `Enter` | Send message (composer) / activate sidebar row / edit or toggle value |
| `Ctrl+J` | New line in the composer |
| `d` | Delete last message / selected tool |
| `↑/↓` | Scroll transcript / navigate sidebar / scroll overlay |
| `←/→` | Adjust parameter / toggle switch (Shift: bigger steps) |
| `Ctrl+P` | Command palette (every action, incl. Get code and base URL) |
| `Ctrl+A` | Attach file |
| `Ctrl+E` | Export playground |
| `Ctrl+L` | Load playground |
| `Ctrl+T` | Add tool (YAML: name, description, parameters) |
| `Ctrl+S` | Write edited base URL back to the provider YAML (Base URL overlay) |
| `Ctrl+S` | Set structured output schema (Schema overlay; empty clears) |

## Setup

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

The `base_url:` in a provider file is only the default. Open **Edit base URL**
from the command palette (`ctrl+p`):

- `Enter` opens the URL for editing. The line below shows it with `${model}` expanded, as it will be sent.
- `Enter` or `Esc` applies it (Esc discards it if invalid). It must start with `http://` or `https://`; an empty value goes back to the default.
- The edit applies immediately and is remembered for that provider for the rest of the session, including across provider switches. Exports record it too.
- `Ctrl+S` writes the URL into the provider's YAML file so it survives restarts. Only the `base_url:` line is touched, so comments and formatting are kept.

## Adding a Custom API

Create `~/.local/share/ai-studio/myapi.yaml`:

```yaml
name: myapi
base_url: https://api.example.com/chat
method: POST

headers:
  Authorization: "Bearer ${MY_API_KEY}"

message_format:
  role_field: role
  content_field: content
  roles:
    user: user
    assistant: assistant

parameters:
  model:
    type: string
    default: my-model
    options: [my-model, my-model-large]
  temperature:
    type: float
    default: 0.7
    min: 0.0
    max: 2.0

response:
  content_path: choices[0].message.content
```

The `configs/` directory in this repo is only the seed source that gets embedded
in the binary. Editing it does not affect a copy that has already been seeded;
edit the files under `~/.local/share/ai-studio/` instead.
