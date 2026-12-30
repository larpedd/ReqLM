use ratatui::style::Style;

/// Which pane owns ↑/↓/←/→ in normal mode. `Tab` cycles these.
#[derive(PartialEq, Clone, Copy)]
pub enum Focus {
    Sidebar,
    Transcript,
    Composer,
}

/// A modal surface drawn over the main layout. While one is open it owns
/// key input; the composer's textarea is the only editor that is not modal.
#[derive(PartialEq, Clone)]
pub enum Overlay {
    FileDialog,
    Export,
    Palette,
    GetCode,
    ProviderYaml,
    BaseUrl,
    Model,
    System,
    AddTool,
    Schema,
    /// Edit a specific parameter by name.
    EditParam(String),
    Credentials,
    /// Add a new credential (optionally pre-filled with a variable name).
    AddCredential,
    /// Supply a result for a pending tool call and continue the turn.
    ToolResult,
}

/// Switches in the sidebar's Tools section.
#[derive(PartialEq, Clone, Copy)]
pub enum ToolToggle {
    Structured,
    Functions
}

/// What a sidebar row does when activated or adjusted. Rows are rebuilt
/// from app state every frame; key handling matches on the kind only.
#[derive(PartialEq, Clone)]
#[allow(dead_code)]
pub enum RowKind {
    /// Section header; the index selects the collapsible slot.
    Header(usize),
    Provider(usize),
    Model,
    System,
    Param(String),
    Toggle(ToolToggle),
    Tool(usize),
    AddTool,
    Info,
}

pub struct SidebarRow {
    pub kind: RowKind,
    pub label: String,
    pub value: String,
    pub label_style: Style,
    pub value_style: Style,
}

/// Command palette entries.
#[derive(PartialEq, Clone, Copy)]
pub enum Cmd {
    Attach,
    Export,
    Load,
    SystemPrompt,
    GetCode,
    EditUrl,
    ViewYaml,
    AddTool,
    Schema,
    Credentials,
    ClearChat,
    /// Answer the pending tool call with a result and continue the turn.
    ReplyAsTool,
    /// Abort the in-flight request.
    CancelRequest,
    Quit,
}

pub const COMMANDS: &[(Cmd, &str, &str)] = &[
    (Cmd::Attach, "Attach file", "ctrl+a"),
    (Cmd::Export, "Export playground", "ctrl+e"),
    (Cmd::Load, "Load playground", "ctrl+l"),
    (Cmd::SystemPrompt, "Edit system instructions", "s"),
    (Cmd::GetCode, "Get code (request preview)", ""),
    (Cmd::EditUrl, "Edit base URL", ""),
    (Cmd::ViewYaml, "View provider YAML", ""),
    (Cmd::AddTool, "Add tool", "ctrl+t"),
    (Cmd::Schema, "Edit structured output schema", ""),
    (Cmd::Credentials, "Manage API keys", "ctrl+k"),
    (Cmd::ReplyAsTool, "Reply to tool call", "ctrl+r"),
    (Cmd::CancelRequest, "Cancel request", "esc"),
    (Cmd::ClearChat, "Clear chat", ""),
    (Cmd::Quit, "Quit", "q"),
];

/// Command palette entries matching a case-insensitive query on label or
/// shortcut. An empty query returns every command in declaration order.
pub fn filtered_commands(query: &str) -> Vec<&'static (Cmd, &'static str, &'static str)> {
    let needle = query.trim().to_ascii_lowercase();
    COMMANDS
        .iter()
        .filter(|(_, label, shortcut)| {
            needle.is_empty()
                || label.to_ascii_lowercase().contains(&needle)
                || shortcut.to_ascii_lowercase().contains(&needle)
        })
        .collect()
}
