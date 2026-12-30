//! ReqLM is a terminal playground for trying LLM APIs, inspired by Postman.
//! Modules separate configuration, session state, HTTP/streaming, input, and rendering.

mod app;
mod config;
mod credentials;
mod graphics;
mod input;
mod playground;
mod request;
mod state;
mod stream;
mod theme;
mod ui;

use anyhow::{Context, Result};
use app::App;
use config::load_configs;
use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use input::{handle_key, handle_mouse, paste_into_focused};
use playground::Message;
use ratatui::{backend::CrosstermBackend, Terminal};
use request::RequestOutcome;
use std::{io, time::Duration};
use ui::draw;

#[tokio::main]
async fn main() -> Result<()> {
    let (configs, seeded) = load_configs().context("Loading API configs")?;

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture, EnableBracketedPaste)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new(configs);
    if let Some(dir) = seeded {
        app.status = format!("Seeded default API configs to {}", dir.display());
    }
    let client = reqwest::Client::new();

    loop {
        app.tick = app.tick.wrapping_add(1);

        // Pick up a finished background request before drawing.
        if app.pending.as_ref().is_some_and(|h| h.is_finished()) {
            let handle = app.pending.take().expect("in-flight request");
            let duration_ms = app
                .request_started
                .take()
                .map(|t| t.elapsed().as_millis() as u64);
            let outcome = handle.await.unwrap_or_else(|e| RequestOutcome::Failed {
                message: format!("Request interrupted: {}", e),
            });
            match outcome {
                RequestOutcome::Response { status, json } => {
                    if status.is_success() {
                        let (content, tool_calls) = app.parse_response(&json);
                        let tokens = app.usage_tokens_from(&json);
                        let finish_reason = app.finish_reason_from(&json);
                        let timestamp = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .ok();
                        app.playground.messages.push(Message {
                            role: "assistant".into(),
                            content,
                            model: app.request_model.take(),
                            attachments: Vec::new(),
                            tool_calls,
                            tool_call_id: None,
                            tool_name: None,
                            duration_ms,
                            tokens,
                            timestamp,
                            finish_reason,
                        });
                        app.usage_tokens = tokens;
                        app.error_text = None;
                        app.message_scroll = u16::MAX;
                        app.status = "Response received".into();
                    } else {
                        app.error_text = Some(format!(
                            "HTTP {}\n\n{}",
                            status,
                            serde_json::to_string_pretty(&json).unwrap_or_default()
                        ));
                        app.message_scroll = u16::MAX;
                        app.status = format!("Error: {}", status);
                    }
                }
                RequestOutcome::Failed { message } => {
                    app.error_text = Some(message.clone());
                    app.message_scroll = u16::MAX;
                    app.status = message;
                }
            }
        }

        // Drain streamed tokens/events; a closed channel finalizes the turn.
        let mut stream_events = Vec::new();
        let mut stream_done = false;
        if let Some(rx) = app.stream_rx.as_mut() {
            loop {
                match rx.try_recv() {
                    Ok(ev) => stream_events.push(ev),
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                    Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                        stream_done = true;
                        break;
                    }
                }
            }
        }
        for ev in stream_events {
            app.apply_stream_event(ev);
        }
        if stream_done {
            app.finish_stream();
        }

        terminal.draw(|f| draw(f, &mut app))?;

        if event::poll(Duration::from_millis(50))? {
            match event::read()? {
                Event::Key(key) => {
                    if handle_key(&mut app, &client, key) {
                        break;
                    }
                }
                Event::Mouse(mouse) => {
                    if handle_mouse(&mut app, &client, mouse) {
                        break;
                    }
                }
                Event::Paste(text) => {
                    paste_into_focused(&mut app, &text);
                }
                _ => {}
            }
        }
    }

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture,
        DisableBracketedPaste
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use config::{load_configs_from, DEFAULT_CONFIGS};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tui_textarea::TextArea;

    /// Temporary directory removed when dropped.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "reqlm-test-{}-{}-{}",
                name,
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    impl std::ops::Deref for TempDir {
        type Target = std::path::Path;

        fn deref(&self) -> &Self::Target {
            &self.0
        }
    }

    fn openai_config(path: PathBuf) -> config::ApiConfig {
        let mut cfg: config::ApiConfig = serde_yaml::from_str(DEFAULT_CONFIGS[0].1).unwrap();
        cfg.path = path;
        cfg
    }

    const OPENAI_BASE_DEFAULT: &str = "https://api.openai.com/v1";
    const OPENAI_URL_DEFAULT: &str = "https://api.openai.com/v1/chat/completions";

    #[test]
    fn active_url_falls_back_to_config_default() {
        let app = App::new(vec![openai_config(PathBuf::new())]);
        assert_eq!(app.active_base_url(), OPENAI_BASE_DEFAULT);
        assert_eq!(app.active_url(), OPENAI_URL_DEFAULT);
        assert_eq!(
            app.resolve_url("https://x/${model}/v1"),
            "https://x/gpt-4o/v1"
        );
    }

    #[test]
    fn commit_url_validates_and_overrides() {
        let mut app = App::new(vec![openai_config(PathBuf::new())]);

        app.url_textarea = TextArea::from("ftp://bad.example".lines());
        assert!(!app.commit_url());
        assert!(app.url_overrides.is_empty());

        app.url_textarea = TextArea::from("  https://proxy.local/v1  ".lines());
        assert!(app.commit_url());
        assert_eq!(app.active_base_url(), "https://proxy.local/v1");
        assert_eq!(app.active_url(), "https://proxy.local/v1/chat/completions");

        app.url_textarea = TextArea::default();
        assert!(app.commit_url());
        assert!(app.url_overrides.is_empty());
        assert_eq!(app.active_base_url(), OPENAI_BASE_DEFAULT);
    }

    #[test]
    fn write_base_url_only_touches_that_line() {
        let dir = TempDir::new("write");
        let path = dir.join("openai.yaml");
        fs::write(
            &path,
            "# my notes\nname: openai\nbase_url: https://old.example\nmethod: POST\n",
        )
        .unwrap();

        let mut app = App::new(vec![openai_config(path.clone())]);
        app.url_textarea = TextArea::from("https://new.example/v1".lines());
        assert!(app.commit_url());
        assert_eq!(app.write_base_url_to_disk().unwrap(), path);

        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "# my notes\nname: openai\nbase_url: https://new.example/v1\nmethod: POST\n"
        );
        assert!(app.url_overrides.is_empty());
        assert_eq!(app.active_base_url(), "https://new.example/v1");
    }

    #[test]
    fn write_base_url_inserts_when_missing_and_keeps_templates_valid() {
        let dir = TempDir::new("insert");
        let path = dir.join("x.yaml");
        fs::write(&path, "name: openai\nmethod: POST\n").unwrap();

        let mut app = App::new(vec![openai_config(path.clone())]);
        let templated = "https://g.example/v1beta/${model}";
        app.url_textarea = TextArea::from(templated.lines());
        assert!(app.commit_url());
        app.write_base_url_to_disk().unwrap();

        let on_disk = fs::read_to_string(&path).unwrap();
        assert_eq!(
            on_disk,
            format!("name: openai\nbase_url: {templated}\nmethod: POST\n")
        );
        let parsed: serde_yaml::Value = serde_yaml::from_str(&on_disk).unwrap();
        assert_eq!(parsed["base_url"].as_str(), Some(templated));
    }

    #[test]
    fn playground_round_trip_carries_url() {
        let mut app = App::new(vec![openai_config(PathBuf::new())]);
        app.url_overrides
            .insert("openai".into(), "https://proxy.local/v1".into());
        let dir = TempDir::new("roundtrip");
        let path = dir.join("pg.yaml");
        fs::write(&path, app.playground_yaml().unwrap()).unwrap();

        let mut restored = App::new(vec![openai_config(PathBuf::new())]);
        restored.load_playground(&path).unwrap();
        assert_eq!(restored.active_base_url(), "https://proxy.local/v1");
        assert_eq!(
            restored.active_url(),
            "https://proxy.local/v1/chat/completions"
        );
    }

    #[test]
    fn loads_legacy_playground_full_url_without_duplicating_endpoint() {
        let mut old = playground::Playground::default();
        old.api = "openai".into();
        old.base_url = "https://proxy.local/v1/chat/completions".into();
        let dir = TempDir::new("legacy-full-url");
        let path = dir.join("pg.yaml");
        fs::write(&path, serde_yaml::to_string(&old).unwrap()).unwrap();

        let mut restored = App::new(vec![openai_config(PathBuf::new())]);
        restored.load_playground(&path).unwrap();
        assert_eq!(restored.active_base_url(), "https://proxy.local/v1");
        assert_eq!(restored.active_url(), old.base_url);
    }

    #[test]
    fn loads_older_playgrounds_without_base_url() {
        let mut old = playground::Playground::default();
        old.name = "old".into();
        old.api = "openai".into();
        old.system_prompt = "hi".into();
        let legacy: String = serde_yaml::to_string(&old)
            .unwrap()
            .lines()
            .filter(|l| !l.starts_with("base_url:"))
            .map(|l| format!("{l}\n"))
            .collect();
        assert!(!legacy.contains("base_url"));

        let dir = TempDir::new("legacy");
        let path = dir.join("legacy.yaml");
        fs::write(&path, legacy).unwrap();

        let mut app = App::new(vec![openai_config(PathBuf::new())]);
        app.load_playground(&path).unwrap();
        assert_eq!(app.playground.base_url, "");
        assert!(app.url_overrides.is_empty());
        assert_eq!(app.active_base_url(), OPENAI_BASE_DEFAULT);
    }

    #[test]
    fn load_configs_seeds_empty_dir_once() {
        let dir = TempDir::new("seed");
        let (configs, seeded) = load_configs_from(&dir).unwrap();
        assert_eq!(seeded, Some(dir.to_path_buf()));
        assert_eq!(configs.len(), DEFAULT_CONFIGS.len());
        assert_eq!(configs[0].name, "anthropic");
        assert!(configs.iter().all(|c| c.path.starts_with(&*dir)));

        let (_, seeded_again) = load_configs_from(&dir).unwrap();
        assert_eq!(seeded_again, None);
    }

    #[test]
    fn load_configs_skips_broken_files() {
        let dir = TempDir::new("broken");
        fs::write(dir.join("a_bad.yaml"), "name: [unterminated").unwrap();
        fs::write(dir.join("b_good.yaml"), DEFAULT_CONFIGS[0].1).unwrap();
        let (configs, seeded) = load_configs_from(&dir).unwrap();
        assert_eq!(seeded, None);
        assert_eq!(configs.len(), 1);
        assert_eq!(configs[0].name, "openai");
    }

    #[test]
    fn writing_to_a_seeded_file_keeps_it_loadable() {
        let dir = TempDir::new("seeded-write");
        let (configs, _) = load_configs_from(&dir).unwrap();
        let google_idx = configs.iter().position(|c| c.name == "google").unwrap();
        let mut app = App::new(configs);
        app.switch_api(google_idx);
        assert_eq!(app.current_config().name, "google");

        let new_url = "https://proxy.local/v1beta";
        app.url_textarea = TextArea::from(new_url.lines());
        assert!(app.commit_url());
        app.write_base_url_to_disk().unwrap();

        let (reloaded, _) = load_configs_from(&dir).unwrap();
        let google = reloaded.iter().find(|c| c.name == "google").unwrap();
        assert_eq!(google.base_url, new_url);
        assert_eq!(google.endpoint, "/models/${model}:generateContent");
        assert_eq!(
            google.request_url(&google.base_url),
            "https://proxy.local/v1beta/models/${model}:generateContent"
        );
        let text = fs::read_to_string(&google.path).unwrap();
        assert!(text.starts_with("# Google Gemini generateContent API"));
        assert!(text.contains("# Google uses separate systemInstruction"));
    }
}
