use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyCode},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    widgets::{Block, Borders, Paragraph},
    Terminal,
};
use serde_json::Value;
use std::{
    collections::VecDeque,
    fs::File,
    io::{stdout, BufRead, BufReader},
    path::Path,
    time::Duration,
};
pub fn watch(path: &Path) -> Result<()> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut lines = VecDeque::new();
    let mut partial = String::new();
    let mut tip = korg_ledger::GENESIS_HASH.to_owned();
    enable_raw_mode()?;
    let result = (|| -> Result<()> {
        execute!(stdout(), EnterAlternateScreen)?;
        let mut term = Terminal::new(CrosstermBackend::new(stdout()))?;
        loop {
            while reader.read_line(&mut partial)? != 0 {
                if !partial.ends_with('\n') {
                    break;
                }
                let row: Value = serde_json::from_str(&partial)?;
                anyhow::ensure!(
                    row["prev_hash"] == tip
                        && row["entry_hash"] == korg_ledger::chain_hash(&row, None),
                    "broken journal chain at {}",
                    row["seq_id"]
                );
                tip = row["entry_hash"].as_str().unwrap().to_owned();
                lines.push_back(format!(
                    "{}  {}  {}",
                    row["seq_id"],
                    row["kind"].as_str().unwrap_or("?"),
                    row["detail"]
                ));
                if lines.len() > 300 {
                    lines.pop_front();
                }
                partial.clear();
            }
            term.draw(|f| {
                let area = f.size();
                let take = usize::from(area.height.saturating_sub(2));
                let text = lines
                    .iter()
                    .skip(lines.len().saturating_sub(take))
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n");
                f.render_widget(
                    Paragraph::new(text).block(
                        Block::default()
                            .borders(Borders::ALL)
                            .title("Governor · q to quit"),
                    ),
                    area,
                );
            })?;
            if event::poll(Duration::from_millis(200))? {
                if let Event::Key(k) = event::read()? {
                    if matches!(k.code, KeyCode::Char('q') | KeyCode::Esc) {
                        break;
                    }
                }
            }
        }
        Ok(())
    })();
    let _ = execute!(stdout(), LeaveAlternateScreen, crossterm::cursor::Show);
    disable_raw_mode()?;
    result
}
