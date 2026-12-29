//! Credentials store for API keys.
//!
//! Stores API keys in a JSON file at `~/.local/share/ai-studio/credentials.json`.
//! Keys are base64-encoded (not truly encrypted, but obfuscated) to avoid
//! plain-text storage. For production use, consider integrating with the
//! system keyring (e.g., via `keyring` crate).

use anyhow::{Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs, path::PathBuf};

/// In-memory credentials store.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Credentials {
    /// Map of variable name (e.g., "OPENAI_API_KEY") to obfuscated value.
    #[serde(default)]
    keys: HashMap<String, String>,
}

impl Credentials {
    /// Load credentials from the default path, creating an empty store if none exists.
    pub fn load() -> Result<Self> {
        let path = credentials_path()?;
        if !path.exists() {
            return Ok(Self::default());
        }
        let content =
            fs::read_to_string(&path).with_context(|| format!("Reading {}", path.display()))?;
        let creds: Credentials = serde_json::from_str(&content)
            .with_context(|| format!("Parsing {}", path.display()))?;
        Ok(creds)
    }

    /// Save credentials to the default path.
    pub fn save(&self) -> Result<PathBuf> {
        let path = credentials_path()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("Creating {}", parent.display()))?;
        }
        let content = serde_json::to_string_pretty(self)?;
        fs::write(&path, content).with_context(|| format!("Writing {}", path.display()))?;

        // Set restrictive permissions on Unix
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = std::fs::Permissions::from_mode(0o600);
            fs::set_permissions(&path, perms)?;
        }

        Ok(path)
    }

    /// Store a key (will be obfuscated).
    pub fn set(&mut self, name: &str, value: &str) {
        let encoded = STANDARD.encode(value.as_bytes());
        self.keys.insert(name.to_string(), encoded);
    }

    /// Retrieve a key (de-obfuscated).
    pub fn get(&self, name: &str) -> Option<String> {
        self.keys.get(name).and_then(|encoded| {
            STANDARD
                .decode(encoded)
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
        })
    }

    /// Remove a key.
    pub fn remove(&mut self, name: &str) -> bool {
        self.keys.remove(name).is_some()
    }

    /// Check if a key exists.
    #[allow(dead_code)]
    pub fn contains(&self, name: &str) -> bool {
        self.keys.contains_key(name)
    }

    /// List all stored key names.
    pub fn keys(&self) -> Vec<&str> {
        self.keys.keys().map(String::as_str).collect()
    }

    /// Number of stored credentials.
    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// Whether the store is empty.
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
}

/// Path to the credentials file.
pub fn credentials_path() -> Result<PathBuf> {
    let base = dirs::data_dir().context("Could not locate the user data directory")?;
    Ok(base.join(env!("CARGO_PKG_NAME")).join("credentials.json"))
}

/// Resolve an environment variable reference, checking the credentials store first,
/// then falling back to actual environment variables.
pub fn resolve_var(creds: &Credentials, name: &str) -> Option<String> {
    // First check credentials store
    if let Some(val) = creds.get(name) {
        if !val.is_empty() {
            return Some(val);
        }
    }
    // Fall back to environment variable
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// Extract variable names referenced in a string (e.g., "${OPENAI_API_KEY}" -> "OPENAI_API_KEY").
pub fn extract_var_refs(s: &str) -> Vec<&str> {
    let mut vars = Vec::new();
    for part in s.split("${").skip(1) {
        if let Some(name) = part.split('}').next() {
            vars.push(name);
        }
    }
    vars
}

/// Provider connection status based on credentials store and env vars.
pub fn provider_status_with_creds(
    headers: &HashMap<String, String>,
    creds: &Credentials,
) -> &'static str {
    let mut referenced = false;
    for v in headers.values() {
        for name in extract_var_refs(v) {
            referenced = true;
            if resolve_var(creds, name).is_some() {
                return "Connected";
            }
        }
    }
    if referenced {
        "No key"
    } else {
        "No auth"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_remove() {
        let mut creds = Credentials::default();

        assert!(!creds.contains("TEST_KEY"));
        assert!(creds.get("TEST_KEY").is_none());

        creds.set("TEST_KEY", "secret_value");
        assert!(creds.contains("TEST_KEY"));
        assert_eq!(creds.get("TEST_KEY"), Some("secret_value".to_string()));

        assert!(creds.remove("TEST_KEY"));
        assert!(!creds.contains("TEST_KEY"));
        assert!(!creds.remove("TEST_KEY"));
    }

    #[test]
    fn obfuscation_works() {
        let mut creds = Credentials::default();
        creds.set("API_KEY", "sk-test123");

        // The stored value should be base64-encoded
        let raw = creds.keys.get("API_KEY").unwrap();
        assert_ne!(raw, "sk-test123");
        assert_eq!(STANDARD.decode(raw).unwrap(), b"sk-test123");

        // But get() should return the original
        assert_eq!(creds.get("API_KEY"), Some("sk-test123".to_string()));
    }

    #[test]
    fn extract_var_refs_works() {
        let s = "Bearer ${OPENAI_API_KEY}";
        assert_eq!(extract_var_refs(s), vec!["OPENAI_API_KEY"]);

        let s2 = "${A} and ${B}";
        assert_eq!(extract_var_refs(s2), vec!["A", "B"]);

        let s3 = "no vars here";
        assert!(extract_var_refs(s3).is_empty());
    }

    #[test]
    fn resolve_var_prefers_creds() {
        let mut creds = Credentials::default();
        creds.set("MY_VAR", "from_creds");

        // Should return from credentials even if env var exists
        std::env::set_var("MY_VAR", "from_env");
        assert_eq!(
            resolve_var(&creds, "MY_VAR"),
            Some("from_creds".to_string())
        );
        std::env::remove_var("MY_VAR");

        // Falls back to env if not in creds
        std::env::set_var("OTHER_VAR", "from_env");
        assert_eq!(
            resolve_var(&creds, "OTHER_VAR"),
            Some("from_env".to_string())
        );
        std::env::remove_var("OTHER_VAR");
    }

    #[test]
    fn provider_status_checks_creds() {
        let mut headers = HashMap::new();
        headers.insert("Authorization".to_string(), "Bearer ${API_KEY}".to_string());

        let creds = Credentials::default();
        assert_eq!(provider_status_with_creds(&headers, &creds), "No key");

        let mut creds_with_key = Credentials::default();
        creds_with_key.set("API_KEY", "test");
        assert_eq!(
            provider_status_with_creds(&headers, &creds_with_key),
            "Connected"
        );
    }
}
