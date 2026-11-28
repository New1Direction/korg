use super::*;
use std::os::unix::{fs::DirBuilderExt, net::UnixListener};

fn slot(dir: &Path, n: u64) -> PathBuf {
    dir.join(format!("{n:020}.json"))
}
fn head(root: &Path, id: Uuid) -> Result<Option<Receipt>> {
    let dir = root.join(id.to_string());
    if !dir.try_exists()? {
        return Ok(None);
    }
    let mut highest = 0;
    for entry in fs::read_dir(&dir)? {
        let name = entry?.file_name();
        let s = name.to_string_lossy();
        if let Some(n) = s.strip_suffix(".json") {
            highest = highest.max(n.parse()?);
        }
    }
    if highest == 0 {
        return Ok(None);
    }
    File::open(&dir)?.sync_all()?;
    Ok(Some(read_json(&slot(&dir, highest))?))
}
pub(super) fn fetch(root: &Path, id: Uuid, count: Option<u64>) -> Result<Receipt> {
    let latest = head(root, id)?.context("run unknown to witness")?;
    match count {
        Some(n) if n < latest.certificate.header.count => {
            read_json(&slot(&root.join(id.to_string()), n))
        }
        Some(n) if n > latest.certificate.header.count => {
            anyhow::bail!("checkpoint beyond durable head")
        }
        _ => Ok(latest),
    }
}
fn accept(root: &Path, key: &SigningKey, pin: &str, req: Request) -> Result<Receipt> {
    let c = req.certificate;
    verify_cert(&c, pin)?;
    let h = &c.header;
    let id = h.context.run_id;
    ensure!(
        h.context.witness == pubkey(key) && h.context.witness != pin,
        "incorrect witness identity"
    );
    let dir = root.join(id.to_string());
    if !dir.try_exists()? {
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
    }
    File::open(root)?.sync_all()?;
    let last = head(root, id)?;
    let duplicate = last.as_ref().is_some_and(|r| r.certificate == c);
    if !duplicate {
        ensure!(
            last.as_ref()
                .is_none_or(|r| r.certificate.header.termination.is_none()),
            "run finalized"
        );
    }
    let n = last.as_ref().map_or(0, |r| r.certificate.header.count);
    ensure!(
        duplicate || n.checked_add(1) == Some(h.count),
        "conflict or replay"
    );
    let previous: Option<Receipt> = if h.count == 1 {
        None
    } else if duplicate {
        Some(read_json(&slot(&dir, h.count - 1))?)
    } else {
        last.clone()
    };
    if let Some(ref p) = previous {
        verify_receipt(p, &pubkey(key))?;
        ensure!(p.certificate.header.context == h.context, "changed context");
    }
    ensure!(
        h.previous_receipt == previous.as_ref().map(receipt_hash).transpose()?,
        "previous receipt mismatch"
    );
    let prev = previous
        .as_ref()
        .map_or(GENESIS, |p| p.certificate.header.tip.as_str());
    row_valid(&req.row, h.count, prev, &h.context)?;
    end_valid(&req.row, h.termination.as_ref())?;
    ensure!(req.row["entry_hash"] == h.tip, "checkpoint tip mismatch");
    if duplicate {
        return Ok(last.unwrap());
    }
    let target = slot(&dir, h.count);
    let receipt = Receipt {
        schema: RECEIPT.into(),
        signature: sign(key, RECEIPT, &c)?,
        certificate: c,
    };
    persist(&target, &serde_json::to_vec(&receipt)?, false)?;
    Ok(receipt)
}
pub(super) fn serve(socket: &Path, root: &Path, key: SigningKey, pin: &str) -> Result<()> {
    ensure!(
        root.is_dir(),
        "create a private durable store directory before serving"
    );
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join(".lock"))?;
    fs2::FileExt::try_lock_exclusive(&lock)?;
    let listener = UnixListener::bind(socket)?;
    fs::set_permissions(socket, fs::Permissions::from_mode(0o600))?;
    for stream in listener.incoming() {
        let mut s = stream?;
        let result = (|| -> Result<Receipt> {
            accept(root, &key, pin, wire::decode(&wire::receive(&mut s)?)?)
        })();
        let response = match result {
            Ok(r) => serde_json::to_vec(&r)?,
            Err(e) => serde_json::to_vec(&json!({"error":e.to_string()}))?,
        };
        let _ = wire::send(&mut s, &response);
    }
    Ok(())
}
