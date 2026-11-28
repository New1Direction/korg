use super::*;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
mod availability;
mod model;
mod time;
use model::*;
mod verify;

#[derive(Args)]
pub struct Store {
    /// Existing mode-0700 directory owned by this dedicated resource account
    #[arg(long)]
    dir: PathBuf,
    #[arg(long)]
    owner_key: PathBuf,
}
#[derive(Subcommand)]
pub enum Action {
    /// Atomically initialize an empty object and issue its one grant
    Init {
        #[command(flatten)]
        store: Store,
        #[arg(long)]
        run_id: Uuid,
        #[arg(long)]
        resource: Uuid,
        #[arg(long)]
        holder: String,
        #[arg(long)]
        governor_policy: PathBuf,
        #[arg(long)]
        expires_unix: i64,
    },
    /// Sign an append intent with the capability holder's key
    Request {
        #[arg(long)]
        grant: PathBuf,
        #[arg(long)]
        trusted_owner: String,
        #[arg(long)]
        holder_key: PathBuf,
        #[arg(long)]
        request_id: Uuid,
        #[arg(long)]
        value: i32,
    },
    /// Fixed resource-side endpoint: read exactly one bounded signed JSON request on stdin
    Append(Store),
    Revoke(Store),
    Close(Store),
    /// Return an owner-authenticated, consistent read of the actual object and receipt
    Fetch {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        trusted_owner: String,
    },
    /// Independently acknowledge seeing a particular signed grant (not its use)
    ObserveGrant {
        #[arg(long)]
        grant: PathBuf,
        #[arg(long)]
        trusted_owner: String,
        #[arg(long)]
        witness_key: PathBuf,
    },
    Audit(verify::Inputs),
}
fn load_key(path: &Path) -> Result<SigningKey> {
    Ok(SigningKey::from_bytes(&*keyfile(path)?))
}
struct Locked {
    _directory: File,
    path: PathBuf,
    key: SigningKey,
}
fn lock_directory(path: &Path) -> Result<(File, PathBuf)> {
    ensure!(
        !fs::symlink_metadata(path)?.is_symlink(),
        "resource directory cannot be a symlink"
    );
    let path = path.canonicalize()?;
    let uid = unsafe { libc::geteuid() };
    for parent in path.ancestors().skip(1) {
        let md = parent.metadata()?;
        let mode = md.permissions().mode();
        ensure!(
            (md.uid() == uid || md.uid() == 0)
                && (mode & 0o022 == 0 || (md.uid() == 0 && mode & 0o1000 != 0)),
            "resource path crosses an untrusted directory"
        );
    }
    let dir = File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(&path)?;
    let md = dir.metadata()?;
    ensure!(
        md.uid() == unsafe { libc::geteuid() } && md.permissions().mode() & 0o777 == 0o700,
        "expected private owner-only resource directory"
    );
    fs2::FileExt::lock_exclusive(&dir)?;
    // Complete a previous process's interrupted post-rename durability barrier.
    dir.sync_all()?;
    File::open(path.parent().context("resource needs a parent")?)?.sync_all()?;
    Ok((dir, path.join("object.json")))
}
fn read_inventory(path: &Path, pin: &str) -> Result<Signed<Snapshot>> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let md = file.metadata()?;
    ensure!(
        md.is_file()
            && md.uid() == unsafe { libc::geteuid() }
            && md.permissions().mode() & 0o777 == 0o600
            && md.nlink() == 1,
        "expected exclusively owned private resource file with a single link"
    );
    let mut bytes = Vec::new();
    file.take(MAX_WIRE + 1).read_to_end(&mut bytes)?;
    let disk: Signed<Snapshot> = wire::decode(&bytes)?;
    disk.verify(pin, INVENTORY)?;
    disk.body.validate(pin)?;
    Ok(disk)
}
impl Store {
    fn lock(self) -> Result<Locked> {
        let (dir, path) = lock_directory(&self.dir)?;
        Ok(Locked {
            _directory: dir,
            path,
            key: load_key(&self.owner_key)?,
        })
    }
}
impl Locked {
    fn read(&self) -> Result<Signed<Snapshot>> {
        read_inventory(&self.path, &pubkey(&self.key))
    }
    fn save(&self, s: Snapshot, replace: bool) -> Result<Signed<Snapshot>> {
        s.validate(&pubkey(&self.key))?;
        let signed = Signed::new(s, &self.key, INVENTORY)?;
        persist(&self.path, &serde_json::to_vec(&signed)?, replace)?;
        Ok(signed)
    }
    fn update<T>(&self, op: impl FnOnce(&mut Snapshot, &SigningKey) -> Result<T>) -> Result<T> {
        let disk = self.read()?;
        let mut next = disk.body.clone();
        let result = op(&mut next, &self.key)?;
        if next != disk.body {
            self.save(next, true)?;
        }
        Ok(result)
    }
}
pub(super) fn execute(action: Action) -> Result<i32> {
    match action {
        Action::Init {
            store,
            run_id,
            resource,
            holder,
            governor_policy,
            expires_unix,
        } => {
            let store = store.lock()?;
            ensure!(
                expires_unix > chrono::Utc::now().timestamp(),
                "expiration must be in future"
            );
            let policy = Policy {
                operation: "append".into(),
                maximum: 1,
                expires_unix,
            };
            let grant = Signed::new(
                Grant {
                    run_id,
                    resource,
                    epoch: Uuid::new_v4(),
                    grant_id: Uuid::new_v4(),
                    holder,
                    owner: pubkey(&store.key),
                    governor_policy: policy_hash(&read_json(&governor_policy)?)?,
                    policy_digest: digest("korg/resource/policy/v1", &policy)?,
                    policy,
                },
                &store.key,
                GRANT,
            )?;
            store.save(
                Snapshot {
                    object: Body {
                        grant: grant.clone(),
                        item: None,
                        consumed: 0,
                        receipt: None,
                        revoked_at: None,
                    },
                    closure: None,
                },
                false,
            )?;
            emit(&grant)?;
        }
        Action::Request {
            grant,
            trusted_owner,
            holder_key,
            request_id,
            value,
        } => {
            let grant = read_json(&grant)?;
            check_grant(&grant, &trusted_owner)?;
            let key = load_key(&holder_key)?;
            ensure!(pubkey(&key) == grant.body.holder, "incorrect holder");
            emit(&Signed::new(
                Intent {
                    grant: grant_id(&grant)?,
                    operation: "append".into(),
                    request_id,
                    value,
                },
                &key,
                INTENT,
            )?)?;
        }
        Action::Append(store) => {
            // Read input before taking the transaction lock.
            let mut data = Vec::new();
            std::io::stdin().take(MAX_WIRE + 1).read_to_end(&mut data)?;
            let request = wire::decode(&data)?;
            let receipt = store
                .lock()?
                .update(|s, k| s.append(request, chrono::Utc::now().timestamp(), k))?;
            emit(&receipt)?;
        }
        Action::Fetch { dir, trusted_owner } => {
            let (_lock, path) = lock_directory(&dir)?;
            emit(&read_inventory(&path, &trusted_owner)?)?;
        }
        Action::Close(store) => {
            store.lock()?.update(|s, k| s.close(k))?;
        }
        Action::Revoke(store) => {
            store.lock()?.update(|s, _| {
                ensure!(s.closure.is_none(), "epoch closed");
                s.object.revoked_at = Some(s.object.consumed);
                Ok(())
            })?;
        }
        Action::ObserveGrant {
            grant,
            trusted_owner,
            witness_key,
        } => {
            let grant = read_json(&grant)?;
            check_grant(&grant, &trusted_owner)?;
            let key = load_key(&witness_key)?;
            ensure!(
                pubkey(&key) != trusted_owner && pubkey(&key) != grant.body.holder,
                "independent witness required"
            );
            emit(&Signed::new(grant_id(&grant)?, &key, OBSERVED)?)?;
        }
        Action::Audit(i) => return verify::audit(i),
    }
    Ok(0)
}

#[cfg(test)]
mod tests;
