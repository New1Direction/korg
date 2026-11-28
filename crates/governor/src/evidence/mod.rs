mod artifact;
mod audit;
mod resource;
mod store;
mod wire;
use anyhow::{ensure, Context, Result};
use clap::{Args, Subcommand};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rand::{rngs::OsRng, RngCore};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::{
        fs::{FileTypeExt, PermissionsExt},
        io::FromRawFd,
        net::UnixStream,
    },
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;
use zeroize::Zeroizing;

const CHECKPOINT: &str = "korg/governor/checkpoint/v1";
const RECEIPT: &str = "korg/governor/receipt/v1";
const MAX_WIRE: u64 = 1024 * 1024;
const GENESIS: &str = korg_ledger::GENESIS_HASH;

#[derive(Subcommand)]
pub enum Action {
    /// Operate or audit a separately owned single-append object
    Resource {
        #[command(subcommand)]
        action: resource::Action,
    },
    /// Generate an Ed25519 seed file and print its public verification key
    Keygen {
        #[arg(long)]
        output: PathBuf,
    },
    /// Generate a separate AES-256 artifact key
    ArtifactKeygen {
        #[arg(long)]
        output: PathBuf,
    },
    /// Show the policy this governor would apply (omit the wrapped command)
    Policy {
        #[command(flatten)]
        rules: crate::Rules,
        #[arg(long)]
        mcp: bool,
    },
    /// Operate on a witness host independently administered from the execution host
    Serve {
        #[arg(long)]
        socket: PathBuf,
        #[arg(long)]
        store: PathBuf,
        #[arg(long)]
        witness_key: PathBuf,
        #[arg(long)]
        trusted_signer: String,
    },
    /// Retrieve the witness's durable head on its own host
    Fetch {
        #[arg(long)]
        store: PathBuf,
        #[arg(long)]
        run_id: Uuid,
        /// Retrieve a durable prefix receipt by sequence number
        #[arg(long, value_parser=clap::value_parser!(u64).range(1..))]
        count: Option<u64>,
    },
    /// Resubmit an already signed pending checkpoint after a lost acknowledgement
    Retry {
        #[arg(long)]
        pending: PathBuf,
        #[arg(long)]
        socket: PathBuf,
        #[arg(long)]
        trusted_witness: String,
    },
    /// Assess retained run evidence offline
    #[command(
        after_help = "Example: governor evidence audit --journal journal.jsonl --receipt receipt.json --expected-policy policy.json --run-id <uuid> --trusted-signer <hex> --trusted-witness <hex>"
    )]
    Audit(audit::Inputs),
    /// Encrypt an explicitly selected artifact outside the journal
    Encrypt {
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    /// Decrypt an explicitly selected artifact, with a separate custody key
    Decrypt {
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
}
#[derive(Args, Default)]
pub struct Options {
    /// Pin the run identity before launch
    #[arg(long,requires_all=["signing_fd","witness_socket","trusted_witness"])]
    pub run_id: Option<Uuid>,
    /// Read exactly 32 secret bytes from a dedicated pipe, closed before launch
    #[arg(long,requires="run_id",value_parser=clap::value_parser!(i32).range(3..))]
    signing_fd: Option<i32>,
    #[arg(skip)]
    key: Option<SigningKey>,
    #[arg(long, requires = "run_id")]
    witness_socket: Option<PathBuf>,
    #[arg(long, requires = "run_id")]
    trusted_witness: Option<String>,
    /// Bind an already encrypted governor artifact (repeatable)
    #[arg(long, requires = "run_id")]
    artifacts: Vec<PathBuf>,
}
impl Options {
    /// Called before the runtime starts or the supervisor opens files. An absent
    /// inherited descriptor must never resolve to a later supervisor resource.
    pub fn take_inherited_key(&mut self) -> Result<()> {
        let Some(fd) = self.signing_fd.take() else {
            return Ok(());
        };
        ensure!(
            unsafe { libc::fcntl(fd, libc::F_GETFD) } >= 0,
            "invalid inherited signing descriptor"
        );
        // The CLI transfers ownership of this inherited descriptor (>= 3).
        let pipe = unsafe { File::from_raw_fd(fd) };
        ensure!(
            pipe.metadata()?.file_type().is_fifo(),
            "signing descriptor must be a pipe"
        );
        self.key = Some(SigningKey::from_bytes(&*seed(pipe)?));
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct ContextData {
    run_id: Uuid,
    policy: String,
    governor_version: String,
    genesis: String,
    signer: String,
    witness: String,
    artifacts: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct End {
    pub reason: String,
    pub status: i32,
    pub child_exit_code: Option<i32>,
    pub child_signal: Option<i32>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Header {
    schema: String,
    context: ContextData,
    count: u64,
    tip: String,
    previous_receipt: Option<String>,
    termination: Option<End>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Cert {
    header: Header,
    signature: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Receipt {
    schema: String,
    certificate: Cert,
    signature: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    certificate: Cert,
    row: Value,
}

fn canonical<T: Serialize>(v: &T) -> Result<Vec<u8>> {
    let val = serde_json::to_value(v)?;
    if let Some(err) = korg_ledger::canon_domain_error(&val) {
        anyhow::bail!(err)
    }
    Ok(korg_ledger::canonicalize(&val))
}
fn message(domain: &str, value: &impl Serialize) -> Result<Vec<u8>> {
    let mut bytes = domain.as_bytes().to_vec();
    bytes.push(0);
    bytes.extend(canonical(value)?);
    Ok(bytes)
}
fn digest(domain: &str, value: &impl Serialize) -> Result<String> {
    Ok(hex::encode(Sha256::digest(message(domain, value)?)))
}
fn pubkey(key: &SigningKey) -> String {
    hex::encode(key.verifying_key().as_bytes())
}
fn sign(key: &SigningKey, domain: &str, v: &impl Serialize) -> Result<String> {
    Ok(hex::encode(key.sign(&message(domain, v)?).to_bytes()))
}
fn check(pin: &str, domain: &str, v: &impl Serialize, sig: &str) -> Result<()> {
    ensure!(
        !sig.bytes()
            .chain(pin.bytes())
            .any(|b| b.is_ascii_uppercase()),
        "expected lowercase key and signature hex"
    );
    let raw: [u8; 32] = hex::decode(pin)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("invalid key length"))?;
    let k = VerifyingKey::from_bytes(&raw)?;
    ensure!(!k.is_weak(), "weak verification key");
    k.verify_strict(
        &message(domain, v)?,
        &Signature::from_slice(&hex::decode(sig)?)?,
    )?;
    Ok(())
}
fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_WIRE + 1)
        .read_to_end(&mut bytes)?;
    wire::decode(&bytes)
}
fn emit(v: &impl Serialize) -> Result<()> {
    println!("{}", serde_json::to_string(v)?);
    Ok(())
}
fn persist(path: &Path, data: &[u8], replace: bool) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(data)?;
    tmp.as_file().sync_all()?;
    if replace {
        tmp.persist(path)?;
    } else {
        tmp.persist_noclobber(path)?;
    }
    File::open(dir)?.sync_all()?;
    Ok(())
}
fn seed(mut reader: impl Read) -> Result<Zeroizing<[u8; 32]>> {
    let mut raw = Zeroizing::new([0; 32]);
    reader.read_exact(&mut *raw)?;
    ensure!(
        reader.read(&mut [0])? == 0,
        "key must contain exactly 32 bytes"
    );
    Ok(raw)
}
fn keyfile(path: &Path) -> Result<Zeroizing<[u8; 32]>> {
    let f = File::open(path)?;
    let md = f.metadata()?;
    ensure!(
        md.is_file() && md.permissions().mode() & 0o077 == 0,
        "expected a private regular key file"
    );
    seed(f)
}
pub fn policy(r: &crate::Rules, mcp: bool, ca: Option<&[u8]>) -> Result<Value> {
    ensure!(
        r.entropy.is_none_or(|v| v.is_finite() && v > 0. && v <= 8.),
        "invalid entropy"
    );
    let mut hosts: Vec<_> = r
        .allow_host
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    hosts.sort();
    hosts.dedup();
    let mut exe = File::open(std::env::current_exe()?)?;
    let mut sha = Sha256::new();
    std::io::copy(&mut exe, &mut sha)?;
    Ok(json!({
        "schema":"korg/governor/policy/v1",
        "allow_hosts":hosts,
        "block_limit":r.block_limit,
        "entropy_f64_bits":r.entropy.map(|v|format!("{:016x}",v.to_bits())),
        "no_spawn":r.no_spawn,
        "external_sandbox":r.external_sandbox,
        "os":std::env::consts::OS,
        "mcp_stdio":mcp,
        "governor_version":env!("CARGO_PKG_VERSION"),
        "executable_sha256":hex::encode(sha.finalize()),
        "extra_ca_sha256":ca.map(|b|hex::encode(Sha256::digest(b)))
    }))
}
fn policy_hash(p: &Value) -> Result<String> {
    digest("korg/governor/policy-digest/v1", p)
}
fn verify_cert(c: &Cert, pin: &str) -> Result<()> {
    let h = &c.header;
    ensure!(
        h.schema == CHECKPOINT
            && h.context.signer == pin
            && h.context.genesis == GENESIS
            && h.count > 0,
        "invalid checkpoint context"
    );
    check(pin, CHECKPOINT, h, &c.signature)
}
fn verify_receipt(r: &Receipt, pin: &str) -> Result<()> {
    ensure!(
        r.schema == RECEIPT && r.certificate.header.context.witness == pin,
        "unexpected witness"
    );
    check(pin, RECEIPT, &r.certificate, &r.signature)
}
fn receipt_hash(r: &Receipt) -> Result<String> {
    digest("korg/governor/receipt-id/v1", r)
}
fn exchange(req: &Request, socket: &Path, pin: &str) -> Result<Receipt> {
    let bytes = serde_json::to_vec(req)?;
    ensure!(bytes.len() as u64 <= MAX_WIRE, "checkpoint too large");
    use socket2::{Domain, SockAddr, Socket, Type};
    let transport = Socket::new(Domain::UNIX, Type::STREAM, None)?;
    transport
        .connect_timeout(&SockAddr::unix(socket)?, Duration::from_secs(5))
        .context("witness unavailable")?;
    let mut s: UnixStream = transport.into();
    wire::send(&mut s, &bytes)?;
    s.shutdown(std::net::Shutdown::Write)?;
    let response: Value = wire::decode(&wire::receive(&mut s)?)?;
    if let Some(reason) = response.get("error") {
        anyhow::bail!("witness refused checkpoint: {reason}")
    }
    let r: Receipt = serde_json::from_value(response)?;
    verify_receipt(&r, pin)?;
    ensure!(
        r.certificate == req.certificate,
        "witness acknowledged another checkpoint"
    );
    Ok(r)
}
pub struct Capture {
    key: SigningKey,
    ctx: ContextData,
    socket: PathBuf,
    dir: PathBuf,
    previous: Option<String>,
}
impl Capture {
    pub fn open(o: &mut Options, dir: &Path, policy: &Value) -> Result<Self> {
        let key = o.key.take().context("missing inherited signing key")?;
        let mut artifacts = o
            .artifacts
            .iter()
            .map(|p| artifact::commit(p))
            .collect::<Result<Vec<_>>>()?;
        artifacts.sort();
        artifacts.dedup();
        let ctx = ContextData {
            run_id: o.run_id.context("missing UUID")?,
            signer: pubkey(&key),
            witness: o.trusted_witness.clone().context("missing witness pin")?,
            policy: policy_hash(policy)?,
            governor_version: env!("CARGO_PKG_VERSION").into(),
            genesis: GENESIS.into(),
            artifacts,
        };
        ensure!(ctx.signer != ctx.witness, "use independent role keys");
        Ok(Self {
            key,
            ctx,
            socket: o.witness_socket.clone().context("missing witness socket")?,
            dir: dir.into(),
            previous: None,
        })
    }
    pub fn start(&self) -> Result<Value> {
        Ok(serde_json::to_value(&self.ctx)?)
    }
    pub fn observe(&mut self, row: &Value, end: Option<End>) -> Result<()> {
        let h = Header {
            schema: CHECKPOINT.into(),
            context: self.ctx.clone(),
            count: row["seq_id"].as_u64().context("missing sequence")?,
            tip: row["entry_hash"].as_str().context("missing tip")?.into(),
            previous_receipt: self.previous.clone(),
            termination: end,
        };
        let cert = Cert {
            signature: sign(&self.key, CHECKPOINT, &h)?,
            header: h,
        };
        let request = Request {
            certificate: cert.clone(),
            row: row.clone(),
        };
        let pending = self.dir.join("pending.json");
        persist(&pending, &serde_json::to_vec(&request)?, true)?;
        let r = exchange(&request, &self.socket, &self.ctx.witness)
            .context("obtaining durable witness acknowledgement")?;
        self.previous = Some(receipt_hash(&r)?);
        persist(
            &self.dir.join("certificate.json"),
            &serde_json::to_vec(&cert)?,
            true,
        )?;
        fs::remove_file(pending)?;
        Ok(())
    }
}
pub fn execute(action: Action) -> Result<i32> {
    let signing = matches!(&action, Action::Keygen { .. });
    match action {
        Action::Resource { action } => return resource::execute(action),
        Action::Keygen { output } | Action::ArtifactKeygen { output } => {
            let mut bytes = Zeroizing::new([0; 32]);
            OsRng.fill_bytes(&mut *bytes);
            persist(&output, &*bytes, false)?;
            if signing {
                println!("{}", pubkey(&SigningKey::from_bytes(&bytes)));
            }
        }
        Action::Policy { rules, mcp } => {
            emit(&policy(&rules, mcp, crate::extra_ca()?.as_deref())?)?
        }
        Action::Serve {
            socket,
            store,
            witness_key,
            trusted_signer,
        } => store::serve(
            &socket,
            &store,
            SigningKey::from_bytes(&*keyfile(&witness_key)?),
            &trusted_signer,
        )?,
        Action::Fetch {
            store,
            run_id,
            count,
        } => emit(&store::fetch(&store, run_id, count)?)?,
        Action::Retry {
            pending,
            socket,
            trusted_witness,
        } => emit(&exchange(&read_json(&pending)?, &socket, &trusted_witness)?)?,
        Action::Audit(i) => return audit::run(i),
        Action::Encrypt { key, input, output } => artifact::crypt(true, &key, &input, &output)?,
        Action::Decrypt { key, input, output } => artifact::crypt(false, &key, &input, &output)?,
    }
    Ok(0)
}

fn row_valid(row: &Value, count: u64, prev: &str, ctx: &ContextData) -> Result<()> {
    let obj = row.as_object().context("expected journal object")?;
    ensure!(
        obj.len() == 6
            && ["seq_id", "hlc", "kind", "detail", "prev_hash", "entry_hash"]
                .iter()
                .all(|k| obj.contains_key(*k)),
        "unexpected row fields"
    );
    canonical(row)?;
    ensure!(
        row["seq_id"].as_u64() == Some(count)
            && row["prev_hash"] == prev
            && row["entry_hash"] == korg_ledger::chain_hash(row, None),
        "invalid journal link or sequence"
    );
    let kind = row["kind"].as_str().context("missing row kind")?;
    ensure!((count == 1) == (kind == "start"), "unexpected start");
    if count == 1 {
        ensure!(
            row["detail"]["evidence"] == serde_json::to_value(ctx)?,
            "start context mismatch"
        );
    }
    Ok(())
}
fn end_valid(row: &Value, end: Option<&End>) -> Result<()> {
    ensure!(
        (row["kind"] == "exit") == end.is_some(),
        "termination marker mismatch"
    );
    if let Some(e) = end {
        ensure!(
            row["detail"] == serde_json::to_value(e)?
                && ((e.child_exit_code.is_some_and(|n| (0..=255).contains(&n))
                    && e.child_signal.is_none())
                    || (e.child_signal.is_some_and(|n| (1..=127).contains(&n))
                        && e.child_exit_code.is_none()))
                && match e.reason.as_str() {
                    "exited" => e.child_exit_code == Some(e.status),
                    "signal" => e.child_signal.map(|s| s + 128) == Some(e.status),
                    "interrupted" | "proxy_failure" | "trip" => e.status == 125,
                    _ => false,
                },
            "invalid termination"
        );
    }
    Ok(())
}
