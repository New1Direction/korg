use anyhow::Result;
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{self, Event, KeyCode},
    execute, queue,
    style::Print,
    terminal::{
        self, disable_raw_mode, enable_raw_mode, Clear, ClearType, EnterAlternateScreen,
        LeaveAlternateScreen,
    },
};
use serde_json::Value;
use std::{
    collections::VecDeque,
    fs::File,
    io::{stdout, BufRead, BufReader, Write},
    path::Path,
    time::Duration,
};
use unicode_width::UnicodeWidthChar;

// The cockpit has one full-screen text view. Clip to cells and keep evidence
// control characters out of the terminal command stream.
fn clipped(text: &str, columns: u16) -> String {
    let mut left = usize::from(columns);
    text.chars()
        .filter(|c| !c.is_control())
        .take_while(|c| {
            let width = c.width().unwrap_or(0);
            if width > left {
                return false;
            }
            left -= width;
            true
        })
        .collect()
}

pub fn watch(path: &Path) -> Result<()> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut lines = VecDeque::new();
    let mut partial = String::new();
    let mut tip = korg_ledger::GENESIS_HASH.to_owned();
    enable_raw_mode()?;
    let result = (|| -> Result<()> {
        let mut screen = stdout().lock();
        execute!(screen, EnterAlternateScreen, Hide)?;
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
            let (columns, rows) = terminal::size()?;
            queue!(
                screen,
                MoveTo(0, 0),
                Clear(ClearType::All),
                Print(clipped("Governor · q to quit", columns))
            )?;
            let take = usize::from(rows.saturating_sub(1));
            for (index, line) in lines
                .iter()
                .skip(lines.len().saturating_sub(take))
                .enumerate()
            {
                queue!(
                    screen,
                    MoveTo(0, index as u16 + 1),
                    Print(clipped(line, columns))
                )?;
            }
            screen.flush()?;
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
    let _ = execute!(stdout(), LeaveAlternateScreen, Show);
    disable_raw_mode()?;
    result
}
