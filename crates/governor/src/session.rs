use anyhow::{ensure, Result};
use korg_registry::HlcTimestamp;
use regex::bytes::Regex;
use serde_json::{json, Value};
use std::{
    fs::{File, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::{Arc, LazyLock, Mutex},
};

pub type Shared = Arc<Mutex<Session>>;
pub struct Session {
    pub capture: Option<crate::evidence::Capture>,
    sealed: bool,
    file: File,
    clock: HlcTimestamp,
    seq: u64,
    pub tip: String,
    pub active: bool,
    pub pgid: i32,
    denied: u32,
    limit: u32,
}

impl Session {
    pub fn open(path: &Path, limit: u32) -> Result<Self> {
        Ok(Self {
            capture: None,
            sealed: false,
            file: OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)?,
            clock: HlcTimestamp::default(),
            seq: 1,
            tip: korg_ledger::GENESIS_HASH.into(),
            active: true,
            pgid: 0,
            denied: 0,
            limit,
        })
    }

    pub fn record(&mut self, kind: &str, detail: Value) -> Result<()> {
        ensure!(!self.sealed, "journal closed or evidence unavailable");
        self.clock = self.clock.tick(chrono::Utc::now().timestamp_millis());
        let mut row = json!({"seq_id": self.seq, "hlc": self.clock, "kind": kind, "detail":detail, "prev_hash":self.tip});
        let hash = korg_ledger::chain_hash(&row, None);
        row["entry_hash"] = json!(hash);
        let mut line = serde_json::to_vec(&row)?;
        line.push(b'\n');
        if let Err(err) = self.file.write_all(&line) {
            self.sealed = true;
            self.revoke();
            return Err(err.into());
        }
        if let Some(capture) = &mut self.capture {
            let end = if kind == "exit" {
                Some(serde_json::from_value(row["detail"].clone())?)
            } else {
                None
            };
            if let Err(error) = self
                .file
                .sync_data()
                .map_err(anyhow::Error::from)
                .and_then(|_| capture.observe(&row, end))
            {
                self.sealed = true;
                self.revoke();
                return Err(error);
            }
        }
        self.sealed = kind == "exit";
        self.tip = hash;
        self.seq += 1;
        Ok(())
    }

    pub fn revoke(&mut self) {
        self.active = false;
        if self.pgid > 0 {
            unsafe {
                libc::kill(-self.pgid, libc::SIGKILL);
            }
        }
    }

    pub fn trip(&mut self, reason: &str) -> Result<()> {
        if self.active {
            self.revoke();
            self.record("trip", json!(reason))?;
        }
        Ok(())
    }

    pub fn outcome(&mut self, status: u16) -> Result<()> {
        ensure!(self.active, "session revoked");
        self.denied = if status == 403 { self.denied + 1 } else { 0 };
        self.record("response", json!(status))?;
        if self.denied >= self.limit {
            self.trip("consecutive_denials")?;
        }
        Ok(())
    }
}

static SECRET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:-----BEGIN (?:[A-Z]+ )*PRIVATE KEY-----|AKIA[A-Z0-9]{16}|gh[pousr]_[A-Za-z0-9]{32,}|sk-(?:proj-)?[A-Za-z0-9_-]{32,})").unwrap()
});
pub fn violation(data: &[u8], entropy: Option<f64>) -> Option<&'static str> {
    if SECRET.is_match(data) {
        return Some("secret");
    }
    if let Some(limit) = entropy {
        for word in data
            .split(|b| !(b.is_ascii_alphanumeric() || b"+/=_-".contains(b)))
            .filter(|w| w.len() >= 32)
        {
            let mut counts = [0usize; 256];
            for b in word {
                counts[*b as usize] += 1;
            }
            let bits: f64 = counts
                .into_iter()
                .filter(|&n| n > 0)
                .map(|n| {
                    let p = n as f64 / word.len() as f64;
                    -p * p.log2()
                })
                .sum();
            if bits >= limit {
                return Some("entropy");
            }
        }
    }
    None
}
