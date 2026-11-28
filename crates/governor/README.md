# Governor

Run an existing command with a per-session forward proxy, process group and Korg journal. The default policy allows HTTP hosts, scans request bodies and trips after three consecutive 403 responses or allowlist denials. A trip revokes the session, sends SIGKILL to its process group and returns exit code 125. Ordinary exits preserve the child status. The command inherits its terminal or pipes.

```sh
cargo build --release --locked -p governor
target/release/governor run -- claude
target/release/governor run --allow-host api.openai.com --block-limit 2 -- codex
target/release/governor mcp -- my-stdio-server
```

Use the journal path and final hash printed on stderr for the cockpit and verifier.

```sh
governor watch /path/to/journal.jsonl
governor verify /path/to/journal.jsonl --tip <saved-final-hash>
```

## Enforcement

On macOS the child inherits a Seatbelt profile that restricts outbound sockets to the loopback proxy port and denies filesystem writes under the audit directory. Use `--no-spawn` to deny forks on macOS.

On Linux the launcher creates user, mount, PID and network namespaces, remounts the audit directory read-only, mounts a private procfs and drops capabilities before executing the agent. The only interface is loopback. The launcher passes the proxy listening socket to the supervisor, which performs DNS and opens upstream connections outside the namespace. The kernel must allow unprivileged user namespaces and the required mounts. Startup fails if setup fails. For deployments with their own isolation, `--external-sandbox` delegates egress and filesystem restrictions to that environment.

The audit directory defaults to `~/.korg/governor`. Each run creates a fresh journal using Korg's HLC and hash-chain implementation. Concurrent events are serialized by the supervisor. Keep the final hash separately to detect a removed tail or a rewritten chain after the run. Events contain request host and method, response status, MCP direction and frame length, and trip reason. Request bodies, proxy tokens and provider credentials are omitted. The journal orders observations within a run. Separate runs have independent chains.

## Proxy and MCP compatibility

The wrapper sets upper- and lowercase proxy variables, clears proxy bypass lists, and supplies a temporary public CA certificate to common client trust settings. The CA signing key stays in supervisor memory. Upstream TLS uses public roots plus any parent-provided PEM bundle in `SSL_CERT_FILE`. Clients must support authenticated HTTP proxies and the supplied CA. HTTP/1.1 and streamed responses, including SSE, are supported. Codex CLI 0.172.0 retries WebSocket connections before falling back to HTTPS. Its compressed Responses request and streamed reply work through that fallback. Certificate pinning, WebSocket upgrades and client-certificate authentication require separate client integration.

Requests and MCP frames are limited to 8 MiB. Compressed HTTP bodies must fit that limit both on the wire and after decoding. Secret patterns match private-key markers and common provider-token formats in raw bytes. Optional `--entropy 4.8` also checks runs of at least 32 token characters. HTTP inspection covers authority, path/query and decoded body for identity and Zstandard content encodings. Authentication headers are forwarded. These detectors cover specific patterns and do not classify every secret or encoding. Use exact `--allow-host` entries to restrict destinations.

For an MCP server command, insert `governor mcp --` before its executable. This preserves newline-delimited JSON on stdout. When invoked beneath `governor run`, the MCP wrapper sends each frame to the parent for a decision before forwarding it. A violation trips the whole session. For Claude Code, existing `--mcp-config <file-or-json>` arguments are adapted automatically using session-local copies. Other hosts that create private child pipes need the wrapper in their stdio server configuration. Host-managed MCP catalogs and arbitrary IPC are outside automatic discovery.

The governor controls the wrapped process group and mediated transports. The surrounding host still controls access to local services, inherited descriptors and writable files outside the journal. On macOS a descendant that deliberately leaves the process group can outlive a group kill. Provider-specific trust and transport features should be checked before using a new client.

## Verification

```sh
python3 crates/governor/tests/smoke.py target/release/governor
python3 crates/governor/tests/latency.py target/release/governor
```

The Python 3.11+ smoke test uses loopback HTTP and HTTPS origins, the zstd CLI, a disposable certificate, an MCP echo server and a pseudo-terminal. The latency test measures 200 warm HTTP requests per path with 20 warm-up requests. A Linux musl release can be built with `cargo build --locked --release -p governor --target x86_64-unknown-linux-musl` on a host with the matching toolchain.
