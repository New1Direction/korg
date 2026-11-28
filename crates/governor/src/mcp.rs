use crate::session::{violation, Shared};
use anyhow::{bail, ensure, Result};
use serde_json::json;
use std::io::{BufRead, BufReader, Read, Write};
use std::{
    ffi::OsString,
    path::Path,
    process::{Command, Stdio},
    sync::Arc,
};

pub fn relay(
    input: impl Read,
    mut output: impl Write,
    mut inspect: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let mut input = BufReader::new(input);
    let mut frame = Vec::new();
    loop {
        frame.clear();
        let n = (&mut input)
            .take(8 * 1024 * 1024 + 1)
            .read_until(b'\n', &mut frame)?;
        if n == 0 {
            return Ok(());
        }
        inspect(&frame)?;
        output.write_all(&frame)?;
        output.flush()?;
    }
}

pub fn inspect(
    frame: &[u8],
    session: &Shared,
    direction: &str,
    entropy: Option<f64>,
) -> Result<()> {
    let mut state = session.lock().unwrap();
    ensure!(state.active, "revoked");
    if frame.len() > 8 * 1024 * 1024
        || frame.last() != Some(&b'\n')
        || serde_json::from_slice::<serde_json::Value>(frame).is_err()
    {
        state.trip("invalid_mcp_frame")?;
        bail!("invalid MCP frame")
    }
    if let Some(reason) = violation(frame, entropy) {
        state.trip(reason)?;
        bail!("blocked MCP frame")
    }
    state.record(
        "mcp_message",
        json!({"direction":direction,"bytes":frame.len()}),
    )?;
    drop(state);

    Ok(())
}

// Keep nested servers in the agent process group. Every complete frame receives a
// decision from the outer governor before it crosses the stdio boundary.
pub fn nested(command: &[OsString], endpoint: &str) -> Result<i32> {
    let endpoint = reqwest::Url::parse(endpoint)?;
    ensure!(
        endpoint.scheme() == "http" && endpoint.host_str() == Some("127.0.0.1"),
        "invalid governor endpoint"
    );
    let client = Arc::new(
        reqwest::blocking::Client::builder()
            .proxy(reqwest::Proxy::http(endpoint.as_str())?)
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
    );
    let mut child = Command::new(&command[0])
        .args(&command[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let pid = child.id();
    let send = move |direction: &str, frame: &[u8]| -> Result<()> {
        let response = client
            .post(format!("http://governor.invalid/_mcp/{direction}"))
            .body(frame.to_vec())
            .send()?;
        ensure!(
            response.status().as_u16() == 204,
            "governor rejected MCP frame"
        );
        Ok(())
    };
    let input = child.stdin.take().unwrap();
    let to_server = send.clone();
    std::thread::spawn(move || {
        if relay(std::io::stdin(), input, |f| to_server("to_server", f)).is_err() {
            unsafe {
                libc::kill(pid as i32, libc::SIGKILL);
            }
        }
    });
    if let Err(err) = relay(child.stdout.take().unwrap(), std::io::stdout(), |f| {
        send("from_server", f)
    }) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(err);
    }
    Ok(child.wait()?.code().unwrap_or(125))
}

pub fn wrap_configs(args: &[OsString], dir: &Path) -> Result<Vec<OsString>> {
    let mut result = args.to_vec();
    if !Path::new(&args[0])
        .file_name()
        .is_some_and(|s| s == "claude")
    {
        return Ok(result);
    }
    let exe = std::env::current_exe()?;
    let mut configs = false;
    for (index, arg) in result.iter_mut().enumerate().skip(1) {
        if arg == "--mcp-config" {
            configs = true;
            continue;
        }
        if arg.to_string_lossy().starts_with('-') {
            configs = false;
        }
        if !configs {
            continue;
        }
        let text = arg.to_string_lossy();
        let raw = if text.trim_start().starts_with('{') {
            text.into_owned()
        } else if Path::new(arg).is_file() {
            std::fs::read_to_string(&arg)?
        } else {
            configs = false;
            continue;
        };
        let mut config: serde_json::Value = serde_json::from_str(&raw)?;
        let servers = config["mcpServers"]
            .as_object_mut()
            .ok_or_else(|| anyhow::anyhow!("missing mcpServers in --mcp-config"))?;
        for server in servers.values_mut() {
            if let Some(command) = server["command"].as_str() {
                let mut wrapped = vec![json!("mcp"), json!("--"), json!(command)];
                if let Some(args) = server.get("args") {
                    wrapped.extend(
                        args.as_array()
                            .ok_or_else(|| anyhow::anyhow!("expected MCP argument array"))?
                            .iter()
                            .cloned(),
                    );
                }
                server["args"] = json!(wrapped);
                server["command"] = json!(exe);
            }
        }
        let path = dir.join(format!("mcp-{index}.json"));
        std::fs::write(&path, serde_json::to_vec(&config)?)?;
        *arg = path.into_os_string();
    }
    Ok(result)
}
