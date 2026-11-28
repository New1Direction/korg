mod cockpit;
mod evidence;
#[cfg(target_os = "linux")]
mod linux;
mod mcp;
mod proxy;
mod session;
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use clap::{Args, Parser, Subcommand};
use serde_json::{json, Value};
use session::{Session, Shared};
use std::{
    ffi::OsString,
    fs,
    io::{BufRead, BufReader, IsTerminal},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
};
use tokio::{
    net::TcpListener,
    process::Command,
    signal::unix::{signal, SignalKind},
};
use uuid::Uuid;

#[derive(Parser)]
#[command(
    about = "Mediate a child process and record a verifiable journal",
    version
)]
struct Cli {
    #[command(subcommand)]
    command: Action,
}
#[derive(Subcommand)]
enum Action {
    /// Sign, witness and independently audit governor evidence
    Evidence {
        #[command(subcommand)]
        action: evidence::Action,
    },
    /// Launch an agent with an authenticated HTTP and HTTPS proxy
    #[command(after_help = "Example: governor run -- claude")]
    Run(Run),
    /// Wrap an MCP stdio server, inspecting newline-delimited JSON in both directions
    #[command(after_help = "Example: governor mcp -- my-mcp-server")]
    Mcp(Run),
    /// Follow the journal in a terminal cockpit
    #[command(after_help = "Example: governor watch ./journal.jsonl")]
    Watch { journal: PathBuf },
    /// Verify all links, optionally checking a separately saved tip
    #[command(after_help = "Example: governor verify ./journal.jsonl --tip <hash>")]
    Verify {
        journal: PathBuf,
        #[arg(long)]
        tip: Option<String>,
    },
}
#[derive(Args)]
struct Rules {
    /// Permit these exact hostnames (repeatable). By default allow all hosts.
    #[arg(long)]
    allow_host: Vec<String>,
    /// Kill after this many consecutive 403 responses or host denials
    #[arg(long,default_value="3",value_parser=clap::value_parser!(u32).range(1..))]
    block_limit: u32,
    /// Trip on tokens of at least 32 characters at this Shannon entropy in bits per byte
    #[arg(long)]
    entropy: Option<f64>,
    /// On macOS prohibit the agent from forking child processes
    #[arg(long)]
    no_spawn: bool,
    /// Run without the built-in OS sandbox, for externally contained agents
    #[arg(long)]
    external_sandbox: bool,
}
#[derive(Args)]
struct Run {
    #[command(flatten)]
    rules: Rules,
    #[command(flatten)]
    evidence: evidence::Options,
    /// Place new session directories here
    #[arg(long)]
    audit_dir: Option<PathBuf>,
    #[arg(last=true,required=true,num_args=1..)]
    command: Vec<OsString>,
}
fn extra_ca() -> Result<Option<Vec<u8>>> {
    Ok(std::env::var_os("SSL_CERT_FILE")
        .map(fs::read)
        .transpose()?)
}
fn main() {
    #[cfg(target_os = "linux")]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("__sandbox")) {
        let args = std::env::args_os().skip(2).collect::<Vec<_>>();
        match linux::bootstrap(&args) {
            Ok(code) => std::process::exit(code),
            Err(err) => {
                eprintln!("governor sandbox: {err:#}");
                std::process::exit(1)
            }
        }
    }
    let mut command = Cli::parse().command;
    if let Action::Run(opts) | Action::Mcp(opts) = &mut command {
        if let Err(err) = opts.evidence.take_inherited_key() {
            eprintln!("governor: {err:#}");
            std::process::exit(1)
        }
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let code = match runtime.block_on(entry(command)) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("governor: {err:#}");
            1
        }
    };
    std::process::exit(code)
}
async fn entry(command: Action) -> Result<i32> {
    match command {
        Action::Evidence { action } => evidence::execute(action),
        Action::Run(opts) => run(opts, false).await,
        Action::Mcp(opts) => {
            if let Ok(endpoint) = std::env::var("KORG_GOVERNOR_PROXY") {
                ensure!(
                    opts.rules.allow_host.is_empty()
                        && opts.rules.block_limit == 3
                        && opts.rules.entropy.is_none()
                        && !opts.rules.no_spawn
                        && opts.audit_dir.is_none()
                        && !opts.rules.external_sandbox
                        && opts.evidence.run_id.is_none(),
                    "set nested MCP policy on the outer governor"
                );
                tokio::task::spawn_blocking(move || mcp::nested(&opts.command, &endpoint)).await?
            } else {
                run(opts, true).await
            }
        }
        Action::Watch { journal } => {
            cockpit::watch(&journal)?;
            Ok(0)
        }
        Action::Verify { journal, tip } => {
            let rows = BufReader::new(fs::File::open(journal)?)
                .lines()
                .map(|line| Ok(serde_json::from_str::<Value>(&line?)?))
                .collect::<Result<Vec<_>>>()?;
            ensure!(!rows.is_empty(), "empty journal");
            let errors = korg_ledger::verify_chain(&rows, None);
            ensure!(errors.is_empty(), "{}", errors.join("\n"));
            let end = &rows.last().unwrap()["entry_hash"];
            if let Some(tip) = tip {
                ensure!(end == &tip, "journal tip mismatch");
            }
            println!("{}", end.as_str().unwrap());
            Ok(0)
        }
    }
}
fn launch(opts: &Run, root: &Path, port: u16) -> Result<Command> {
    if opts.rules.external_sandbox {
        ensure!(
            !opts.rules.no_spawn,
            "--no-spawn needs the built-in sandbox"
        );
        return Ok(Command::new(&opts.command[0]));
    }
    ensure!(
        cfg!(target_os = "macos"),
        "on this platform supply an external sandbox and pass --external-sandbox"
    );
    let mut profile = format!(
        r#"(version 1)(allow default)
(deny file-write* (subpath (param "AUDIT")))
(deny network-outbound)
(allow network-outbound (remote tcp "localhost:{port}"))
(deny signal (target others))
(deny process-info* (target others))
"#
    );
    // Prevent replacement of the audit directory through ancestor renames.
    let mut cmd = Command::new("/usr/bin/sandbox-exec");
    for (idx, path) in root.ancestors().enumerate() {
        let name = format!("P{idx}");
        profile.push_str(&format!(
            "(deny file-write-unlink (literal (param \"{name}\")))"
        ));
        cmd.arg("-D").arg(format!("{name}={}", path.display()));
    }
    if opts.rules.no_spawn {
        profile.push_str("(deny process-fork)");
    }
    cmd.arg("-D")
        .arg(format!("AUDIT={}", root.display()))
        .arg("-p")
        .arg(profile)
        .arg("--")
        .arg(&opts.command[0]);
    Ok(cmd)
}
fn pump(
    input: impl std::io::Read + Send + 'static,
    output: impl std::io::Write + Send + 'static,
    state: Shared,
    direction: &'static str,
    entropy: Option<f64>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        if mcp::relay(input, output, |frame| {
            mcp::inspect(frame, &state, direction, entropy)
        })
        .is_err()
        {
            let _ = state.lock().unwrap().trip("mcp_relay_error");
        }
    })
}
async fn run(mut opts: Run, mcp: bool) -> Result<i32> {
    ensure!(
        opts.rules
            .entropy
            .is_none_or(|n| n.is_finite() && n > 0.0 && n <= 8.0),
        "entropy must be in (0,8]"
    );
    let root = match &opts.audit_dir {
        Some(p) => p.clone(),
        None => PathBuf::from(std::env::var_os("HOME").context("set HOME or --audit-dir")?)
            .join(".korg/governor"),
    };
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&root)?;
    let root = root.canonicalize()?;
    let dir = root.join(
        opts.evidence
            .run_id
            .unwrap_or_else(Uuid::new_v4)
            .to_string(),
    );
    fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let journal = dir.join("journal.jsonl");
    let ca = dir.join("ca.pem");
    let state = Arc::new(Mutex::new(Session::open(&journal, opts.rules.block_limit)?));
    let extra_ca = extra_ca()?;
    let mut start = json!({"mcp":mcp,"external_sandbox":opts.rules.external_sandbox});
    if opts.evidence.run_id.is_some() {
        let capture = evidence::Capture::open(
            &mut opts.evidence,
            &dir,
            &evidence::policy(&opts.rules, mcp, extra_ca.as_deref())?,
        )?;
        start["evidence"] = capture.start()?;
        state.lock().unwrap().capture = Some(capture);
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let token = Uuid::new_v4().simple().to_string();
    let url = format!("http://session:{token}@127.0.0.1:{port}");
    let auth = format!("Basic {}", STANDARD.encode(format!("session:{token}")));
    let proxy = Arc::new(proxy::Proxy::new(
        state.clone(),
        auth,
        opts.rules.allow_host.clone(),
        opts.rules.entropy,
        &ca,
        extra_ca.as_deref(),
    )?);
    #[cfg(target_os = "linux")]
    let mut bootstrap = None;
    #[cfg(target_os = "linux")]
    let mut cmd = if !opts.rules.external_sandbox {
        use std::os::fd::AsRawFd;
        ensure!(!opts.rules.no_spawn, "--no-spawn currently requires macOS");
        let (parent, child) = std::os::unix::net::UnixStream::pair()?;
        let fd = child.as_raw_fd();
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.arg("__sandbox")
            .arg(fd.to_string())
            .arg(&root)
            .arg(port.to_string())
            .arg(&opts.command[0]);
        unsafe {
            cmd.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        bootstrap = Some((parent, child));
        cmd
    } else {
        launch(&opts, &root, port)?
    };
    #[cfg(not(target_os = "linux"))]
    let mut cmd = launch(&opts, &root, port)?;
    let config_dir = tempfile::Builder::new()
        .prefix("config-")
        .tempdir_in(&dir)?;
    let command = mcp::wrap_configs(&opts.command, config_dir.path())?;
    cmd.env("KORG_GOVERNOR_PROXY", &url);
    cmd.args(&command[1..]).process_group(0).kill_on_drop(true);
    for name in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "http_proxy",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        cmd.env(name, &url);
    }
    for name in ["NO_PROXY", "no_proxy"] {
        cmd.env(name, "");
    }
    for name in [
        "SSL_CERT_FILE",
        "REQUESTS_CA_BUNDLE",
        "CURL_CA_BUNDLE",
        "NODE_EXTRA_CA_CERTS",
    ] {
        cmd.env(name, &ca);
    }
    if mcp {
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped());
    }
    let mut term = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut hup = signal(SignalKind::hangup())?;
    state.lock().unwrap().record("start", start)?;
    eprintln!("governor journal {}", journal.display());
    let mut child = cmd.spawn().context("launch wrapped command")?;
    let pgid = child.id().context("missing child pid")? as i32;
    state.lock().unwrap().pgid = pgid;
    let foreground =
        !mcp && std::io::stdin().is_terminal() && unsafe { libc::tcgetpgrp(0) == libc::getpgrp() };
    if foreground {
        unsafe {
            libc::signal(libc::SIGTTOU, libc::SIG_IGN);
            libc::tcsetpgrp(0, pgid);
            libc::kill(-pgid, libc::SIGCONT);
        }
    }
    let output = if mcp {
        use std::os::fd::OwnedFd;
        let input: OwnedFd = child.stdin.take().unwrap().into_owned_fd()?;
        let output: OwnedFd = child.stdout.take().unwrap().into_owned_fd()?;
        for fd in [&input, &output] {
            use std::os::fd::AsRawFd;
            let n = fd.as_raw_fd();
            unsafe {
                let flags = libc::fcntl(n, libc::F_GETFL);
                ensure!(
                    flags >= 0 && libc::fcntl(n, libc::F_SETFL, flags & !libc::O_NONBLOCK) == 0,
                    "setting blocking MCP pipe"
                );
            }
        }
        pump(
            std::io::stdin(),
            fs::File::from(input),
            state.clone(),
            "to_server",
            opts.rules.entropy,
        );
        Some(pump(
            fs::File::from(output),
            std::io::stdout(),
            state.clone(),
            "from_server",
            opts.rules.entropy,
        ))
    } else {
        None
    };
    #[cfg(target_os = "linux")]
    let listener = if let Some((parent, child_fd)) = bootstrap {
        drop(child_fd);
        let fd = tokio::task::spawn_blocking(move || linux::receive(parent)).await??;
        TcpListener::from_std(fd)?
    } else {
        listener
    };
    let mut server = tokio::spawn(proxy.listen(listener));
    let mut proxy_failed = false;
    let status = tokio::select! {
        code=child.wait()=>Some(code?),
        _=term.recv()=>None, _=interrupt.recv()=>None, _=hup.recv()=>None, _=&mut server=>{proxy_failed=true;None}
    };
    server.abort();
    if foreground {
        unsafe {
            libc::tcsetpgrp(0, libc::getpgrp());
        }
    }
    // Clean up surviving group members, including inherited MCP pipe writers.
    unsafe {
        libc::kill(-pgid, libc::SIGKILL);
    }
    let reaped = match status {
        Some(s) => s,
        None => child.wait().await?,
    };
    if let Some(handle) = output {
        let _ = handle.join();
    }
    let mut final_state = state.lock().unwrap();
    use std::os::unix::process::ExitStatusExt;
    let code = if !final_state.active {
        125
    } else {
        status.map_or(125, |s| {
            s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0))
        })
    };
    let reason = if !final_state.active {
        "trip"
    } else if proxy_failed {
        "proxy_failure"
    } else if status.is_none() {
        "interrupted"
    } else if status.and_then(|s| s.signal()).is_some() {
        "signal"
    } else {
        "exited"
    };
    final_state.active = false;
    final_state.pgid = 0;
    let detail = if final_state.capture.is_some() {
        json!(evidence::End {
            reason: reason.into(),
            child_exit_code: reaped.code(),
            child_signal: reaped.signal(),
            status: code
        })
    } else {
        json!(code)
    };
    final_state.record("exit", detail)?;
    eprintln!("governor tip {}", final_state.tip);
    Ok(code)
}
