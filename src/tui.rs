//! Terminal UI lifecycle: initialize, event loop, restore.
//!
//! Structure follows the ratatui "Writing Applications" guide:
//! 1. Initialize the terminal (raw mode, alternate screen, mouse, bracketed paste).
//! 2. Loop: pump background work → draw the UI → handle input events.
//! 3. Restore the terminal on exit.

use crate::api;
use crate::app::App;
use crate::input::{handle_key, handle_mouse, paste_into_focused};
use crate::ui::draw;
use anyhow::Result;
use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{backend::CrosstermBackend, Terminal};
use std::{io, time::Duration};

/// Initialize the terminal, run the application loop, and restore on exit.
pub async fn run(app: &mut App<'_>) -> Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    )?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let result = run_loop(app, &mut terminal).await;

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture,
        DisableBracketedPaste
    )?;
    result
}

/// Draw and handle events until the app quits.
async fn run_loop(app: &mut App<'_>, terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> Result<()> {
    let client = reqwest::Client::new();

    loop {
        app.tick = app.tick.wrapping_add(1);

        api::pump(app).await;

        terminal.draw(|f| draw(f, app))?;

        if event::poll(Duration::from_millis(50))? {
            match event::read()? {
                Event::Key(key) => {
                    if handle_key(app, &client, key) {
                        break;
                    }
                }
                Event::Mouse(mouse) => {
                    if handle_mouse(app, &client, mouse) {
                        break;
                    }
                }
                Event::Paste(text) => {
                    paste_into_focused(app, &text);
                }
                _ => {}
            }
        }
    }

    Ok(())
}
