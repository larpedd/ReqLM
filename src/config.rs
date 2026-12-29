//! API provider configuration types and loading.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, fs, path::PathBuf};

/// Provider files bundled into the binary and written to `config_dir()` when
/// nothing is there yet. The copies on disk are the user's to edit.
pub const DEFAULT_CONFIGS: [(&str, &str); 3] = [
    ("openai.yaml", include_str!("../providers/openai.yaml")),
    ("google.yaml", include_str!("../providers/google.yaml")),
    (
        "anthropic.yaml",
        include_str!("../providers/anthropic.yaml"),
    ),
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiConfig {
    pub name: String,
    /// Default base URL as written in the YAML file. It can be overridden
    /// from the UI; see `App::active_base_url`.
    pub base_url: String,
    /// Endpoint path appended to `base_url`. Empty for legacy full-URL configs.
    #[serde(default)]
    pub endpoint: String,
    pub method: String,
    pub headers: HashMap<String, String>,
    pub body: HashMap<String, Value>,
    pub message_format: MessageFormat,
    pub attachments: AttachmentConfig,
    pub tools_format: ToolsFormat,
    pub structured_output: StructuredOutputConfig,
    /// UI-exposed parameters with their type, default, range, and options.
    #[serde(default)]
    pub parameters: HashMap<String, ParamDef>,
    pub response: ResponsePaths,
    /// File the config was loaded from, so UI edits can be written back.
    #[serde(skip)]
    pub path: PathBuf,
}

impl ApiConfig {
    pub fn request_url(&self, base_url: &str) -> String {
        if self.endpoint.is_empty() {
            base_url.to_string()
        } else {
            format!(
                "{}/{}",
                base_url.trim_end_matches('/'),
                self.endpoint.trim_start_matches('/')
            )
        }
    }

    /// Parameter names in a stable order. `parameters` is a `HashMap`, so its
    /// iteration order is arbitrary; the Params list, its detail panel and the
    /// ←/→ adjust handler must all index into this same sequence.
    pub fn param_keys(&self) -> Vec<&str> {
        let mut keys: Vec<&str> = self.parameters.keys().map(String::as_str).collect();
        keys.sort();
        keys
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageFormat {
    pub role_field: String,
    pub content_field: String,
    pub roles: HashMap<String, Option<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachmentConfig {
    pub method: String,
    pub content_structure: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolsFormat {
    pub wrapper_field: String,
    pub tool_structure: Value,
    pub tool_choice_options: HashMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructuredOutputConfig {
    pub json_mode: Option<Value>,
    pub json_schema: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParamDef {
    #[serde(rename = "type")]
    pub param_type: String,
    pub default: Value,
    #[serde(default)]
    pub options: Vec<String>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub maps_to: Option<String>,
}

impl ParamDef {
    /// `min - max` rendered to match the parameter's type, so integer
    /// parameters show `1 - 8192` rather than `1.0 - 8192.0`.
    pub fn range_str(&self) -> Option<String> {
        let (min, max) = (self.min?, self.max?);
        Some(if self.param_type == "integer" {
            format!("{} - {}", min as i64, max as i64)
        } else {
            format!("{:.1} - {:.1}", min, max)
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResponsePaths {
    pub content_path: String,
    pub tool_calls_path: String,
    pub finish_reason_path: String,
    pub usage_path: String,
}

/// Directory holding the provider YAML files: `~/.local/share/ai-studio` on
/// Linux (`$XDG_DATA_HOME` is honoured), the platform equivalent elsewhere.
pub fn config_dir() -> Result<PathBuf> {
    let base = dirs::data_dir().context("Could not locate the user data directory")?;
    Ok(base.join(env!("CARGO_PKG_NAME")))
}

fn is_yaml(path: &std::path::Path) -> bool {
    path.extension()
        .map(|e| e == "yaml" || e == "yml")
        .unwrap_or(false)
}

/// Loads every `*.yaml` in the user config directory. See `load_configs_from`.
pub fn load_configs() -> Result<(Vec<ApiConfig>, Option<PathBuf>)> {
    load_configs_from(&config_dir()?)
}

/// Loads every `*.yaml` in `dir`, sorted by file name so the `1`-`9`
/// shortcuts map to providers consistently. Returns the configs and, when
/// the directory was empty, the path the defaults were seeded to.
pub fn load_configs_from(dir: &std::path::Path) -> Result<(Vec<ApiConfig>, Option<PathBuf>)> {
    fs::create_dir_all(dir).with_context(|| format!("Creating {}", dir.display()))?;

    let mut seeded = None;
    if !fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .any(|e| is_yaml(&e.path()))
    {
        for (name, content) in DEFAULT_CONFIGS {
            fs::write(dir.join(name), content)
                .with_context(|| format!("Writing default {}", name))?;
        }
        seeded = Some(dir.to_path_buf());
    }

    let mut paths: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| is_yaml(p))
        .collect();
    paths.sort();

    let mut configs = Vec::new();
    for path in paths {
        let content =
            fs::read_to_string(&path).with_context(|| format!("Reading {}", path.display()))?;
        match serde_yaml::from_str::<ApiConfig>(&content) {
            Ok(mut cfg) => {
                cfg.path = path;
                configs.push(cfg);
            }
            Err(e) => eprintln!("Failed to parse {:?}: {}", path, e),
        }
    }

    if configs.is_empty() {
        anyhow::bail!("No valid API configs in {}", dir.display());
    }

    Ok((configs, seeded))
}

/// `Connected` when every `${ENV}` var the provider's headers reference is
/// set; `No key` when one is missing; `No auth` when nothing is referenced.
/// Note: Use `credentials::provider_status_with_creds` for credential-aware status.
#[allow(dead_code)]
pub fn provider_status(cfg: &ApiConfig) -> &'static str {
    let mut referenced = false;
    for v in cfg.headers.values() {
        for part in v.split("${").skip(1) {
            if let Some(name) = part.split('}').next() {
                referenced = true;
                if std::env::var(name).map(|v| !v.is_empty()).unwrap_or(false) {
                    return "Connected";
                }
            }
        }
    }
    if referenced {
        "No key"
    } else {
        "No auth"
    }
}
