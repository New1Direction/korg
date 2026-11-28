use crate::session::{violation, Shared};
use anyhow::{ensure, Result};
use bytes::Bytes;
use futures_util::TryStreamExt;
use http_body_util::{combinators::UnsyncBoxBody, BodyExt, Full, Limited, StreamBody};
use hyper::{
    body::{Frame, Incoming},
    server::conn::http1,
    service::service_fn,
    Method, Request, Response, StatusCode,
};
use hyper_util::rt::TokioIo;
use rcgen::{BasicConstraints, Certificate, CertificateParams, IsCa, KeyPair, KeyUsagePurpose};
use serde_json::json;
use std::{convert::Infallible, path::Path, sync::Arc};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::{
    rustls::{pki_types::PrivatePkcs8KeyDer, ServerConfig},
    TlsAcceptor,
};

const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;

fn decode_zstd(data: Bytes) -> Result<Vec<u8>, StatusCode> {
    use std::io::Read;
    let invalid = |_| StatusCode::BAD_REQUEST;
    let mut decoder = zstd::stream::read::Decoder::new(data.as_ref()).map_err(invalid)?;
    decoder.window_log_max(23).map_err(invalid)?;
    let mut decoded = Vec::new();
    decoder
        .take(MAX_REQUEST_BYTES as u64 + 1)
        .read_to_end(&mut decoded)
        .map_err(invalid)?;
    if decoded.len() > MAX_REQUEST_BYTES {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    Ok(decoded)
}

type Body = UnsyncBoxBody<Bytes, reqwest::Error>;
fn reply(code: StatusCode) -> Response<Body> {
    Response::builder()
        .status(code)
        .body(
            Full::new(Bytes::new())
                .map_err(|never| match never {})
                .boxed_unsync(),
        )
        .unwrap()
}

pub struct Proxy {
    pub session: Shared,
    pub auth: String,
    pub hosts: Vec<String>,
    pub entropy: Option<f64>,
    client: reqwest::Client,
    body_slots: tokio::sync::Semaphore,
    ca: Certificate,
    signer: KeyPair,
}
impl Proxy {
    pub fn new(
        session: Shared,
        auth: String,
        hosts: Vec<String>,
        entropy: Option<f64>,
        path: &Path,
    ) -> Result<Self> {
        let signer = KeyPair::generate()?;
        let mut params = CertificateParams::default();
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "Governor session CA");
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::DigitalSignature,
        ];
        let ca = params.self_signed(&signer)?;
        std::fs::write(path, ca.pem())?;
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none());
        let mut client = client;
        if let Some(path) = std::env::var_os("SSL_CERT_FILE") {
            for cert in reqwest::Certificate::from_pem_bundle(&std::fs::read(path)?)? {
                client = client.add_root_certificate(cert);
            }
        }
        let client = client.build()?;
        Ok(Self {
            session,
            auth,
            hosts,
            entropy,
            client,
            body_slots: tokio::sync::Semaphore::new(32),
            ca,
            signer,
        })
    }
    fn tls(&self, host: &str) -> Result<TlsAcceptor> {
        let key = KeyPair::generate()?;
        let cert = CertificateParams::new(vec![host.to_owned()])?.signed_by(
            &key,
            &self.ca,
            &self.signer,
        )?;
        let config = ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.der().clone()],
                PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
            )?;
        Ok(TlsAcceptor::from(Arc::new(config)))
    }
    pub async fn listen(self: Arc<Self>, socket: TcpListener) -> Result<()> {
        loop {
            let (stream, _) = socket.accept().await?;
            stream.set_nodelay(true)?;
            let proxy = self.clone();
            tokio::spawn(async move {
                let _ = proxy.connection(stream).await;
            });
        }
    }
    async fn connection(self: Arc<Self>, stream: TcpStream) -> Result<()> {
        http1::Builder::new()
            .half_close(true)
            .serve_connection(
                TokioIo::new(stream),
                service_fn(move |r| self.clone().handle(r)),
            )
            .with_upgrades()
            .await?;
        Ok(())
    }
    async fn handle(self: Arc<Self>, req: Request<Incoming>) -> Result<Response<Body>, Infallible> {
        Ok(self
            .dispatch(req)
            .await
            .unwrap_or_else(|_| reply(StatusCode::BAD_GATEWAY)))
    }
    async fn dispatch(self: &Arc<Self>, mut req: Request<Incoming>) -> Result<Response<Body>> {
        if !self.session.lock().unwrap().active {
            return Ok(reply(StatusCode::FORBIDDEN));
        }
        if req
            .headers()
            .get("proxy-authorization")
            .and_then(|v| v.to_str().ok())
            != Some(&self.auth)
        {
            let mut res = reply(StatusCode::PROXY_AUTHENTICATION_REQUIRED);
            res.headers_mut()
                .insert("proxy-authenticate", "Basic realm=\"governor\"".parse()?);
            return Ok(res);
        }
        let connect = req.method() == Method::CONNECT;
        let authority = req
            .uri()
            .authority()
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("missing authority"))?;
        let host = authority.host().trim_matches(['[', ']']);
        ensure!(!authority.as_str().contains('@'), "invalid authority");
        if authority.as_str() == "governor.invalid" && !connect {
            ensure!(req.method() == Method::POST, "expected MCP frame");
            let direction = match req.uri().path() {
                "/_mcp/to_server" => "to_server",
                "/_mcp/from_server" => "from_server",
                _ => return Ok(reply(StatusCode::NOT_FOUND)),
            };
            let Ok(body) = Limited::new(req.into_body(), 8 * 1024 * 1024)
                .collect()
                .await
            else {
                self.session.lock().unwrap().trip("invalid_mcp_frame")?;
                return Ok(reply(StatusCode::PAYLOAD_TOO_LARGE));
            };
            crate::mcp::inspect(&body.to_bytes(), &self.session, direction, self.entropy)?;
            return Ok(reply(StatusCode::NO_CONTENT));
        }
        if !self.hosts.is_empty() && !self.hosts.iter().any(|h| h.eq_ignore_ascii_case(host)) {
            self.session.lock().unwrap().outcome(403)?;
            return Ok(reply(StatusCode::FORBIDDEN));
        }
        if connect {
            let tls = self.tls(host)?;
            let upgrade = hyper::upgrade::on(&mut req);
            let proxy = self.clone();
            let dst = authority.to_string();
            tokio::spawn(async move {
                if let Ok(io) = upgrade.await {
                    if let Ok(stream) = tls.accept(TokioIo::new(io)).await {
                        let _ = http1::Builder::new()
                            .half_close(true)
                            .serve_connection(
                                TokioIo::new(stream),
                                service_fn(move |r| {
                                    let proxy = proxy.clone();
                                    let dst = dst.clone();
                                    async move {
                                        Ok::<_, Infallible>(
                                            proxy
                                                .forward(r, "https", &dst)
                                                .await
                                                .unwrap_or_else(|_| reply(StatusCode::BAD_GATEWAY)),
                                        )
                                    }
                                }),
                            )
                            .await;
                    }
                }
            });
            return Ok(reply(StatusCode::OK));
        }
        ensure!(req.uri().scheme_str() == Some("http"), "expected http URL");
        self.forward(req, "http", authority.as_str()).await
    }

    async fn forward(
        &self,
        req: Request<Incoming>,
        scheme: &str,
        authority: &str,
    ) -> Result<Response<Body>> {
        let response = self
            .exchange(req, scheme, authority)
            .await
            .unwrap_or_else(|_| reply(StatusCode::BAD_GATEWAY));
        self.session
            .lock()
            .unwrap()
            .outcome(response.status().as_u16())?;
        Ok(response)
    }

    async fn exchange(
        &self,
        req: Request<Incoming>,
        scheme: &str,
        authority: &str,
    ) -> Result<Response<Body>> {
        let Ok(_slot) = self.body_slots.try_acquire() else {
            return Ok(reply(StatusCode::SERVICE_UNAVAILABLE));
        };
        let (parts, body) = req.into_parts();
        if parts.headers.contains_key("upgrade") {
            return Ok(reply(StatusCode::NOT_IMPLEMENTED));
        }
        let mut encodings = parts.headers.get_all("content-encoding").iter();
        let compressed = match (encodings.next(), encodings.next()) {
            (None, None) => false,
            (Some(value), None) if value.as_bytes().eq_ignore_ascii_case(b"identity") => false,
            (Some(value), None) if value.as_bytes().eq_ignore_ascii_case(b"zstd") => true,
            _ => return Ok(reply(StatusCode::UNSUPPORTED_MEDIA_TYPE)),
        };
        let path = parts.uri.path_and_query().map_or("/", |v| v.as_str());
        ensure!(
            path.starts_with('/') && parts.method != Method::CONNECT,
            "invalid path"
        );
        let url = reqwest::Url::parse(&format!("{scheme}://{authority}{path}"))?;
        if !self.hosts.is_empty()
            && !self.hosts.iter().any(|host| {
                url.host_str().is_some_and(|parsed| {
                    host.eq_ignore_ascii_case(parsed.trim_matches(['[', ']']))
                })
            })
        {
            return Ok(reply(StatusCode::FORBIDDEN));
        }
        let mut headers = parts.headers;
        strip_hop(&mut headers);
        headers.remove("host");
        // Keep only fully inspected request bodies. Responses stream independently.
        let Ok(collected) = Limited::new(body, MAX_REQUEST_BYTES).collect().await else {
            return Ok(reply(StatusCode::PAYLOAD_TOO_LARGE));
        };
        let body = collected.to_bytes();
        let inspected = if compressed {
            if !headers.contains_key("content-encoding") {
                return Ok(reply(StatusCode::BAD_REQUEST));
            }
            let encoded = body.clone();
            match tokio::task::spawn_blocking(move || decode_zstd(encoded)).await? {
                Ok(bytes) => Bytes::from(bytes),
                Err(status) => return Ok(reply(status)),
            }
        } else {
            body.clone()
        };
        let reason = violation(authority.as_bytes(), self.entropy)
            .or_else(|| violation(path.as_bytes(), self.entropy))
            .or_else(|| violation(&inspected, self.entropy));
        {
            let mut state = self.session.lock().unwrap();
            ensure!(state.active, "revoked");
            if let Some(reason) = reason {
                state.trip(reason)?;
                return Ok(reply(StatusCode::FORBIDDEN));
            }
            state.record(
                "request",
                json!({"host":url.host_str(),"method":parts.method.as_str()}),
            )?;
        }
        let res = self
            .client
            .request(parts.method, url)
            .headers(headers)
            .body(body)
            .send()
            .await?;
        let mut out = Response::builder().status(res.status());
        let mut headers = res.headers().clone();
        strip_hop(&mut headers);
        *out.headers_mut().unwrap() = headers;
        Ok(out.body(StreamBody::new(res.bytes_stream().map_ok(Frame::data)).boxed_unsync())?)
    }
}
fn strip_hop(headers: &mut hyper::HeaderMap) {
    let extra: Vec<_> = headers
        .get_all("connection")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|v| v.trim().to_owned())
        .collect();
    for name in extra {
        headers.remove(name);
    }
    for key in [
        "connection",
        "proxy-connection",
        "proxy-authenticate",
        "proxy-authorization",
        "keep-alive",
        "transfer-encoding",
        "upgrade",
        "te",
        "trailer",
    ] {
        headers.remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zstd_limit_applies_across_frames() {
        let frame = zstd::stream::encode_all(&vec![b'x'; MAX_REQUEST_BYTES][..], 1).unwrap();
        assert_eq!(
            decode_zstd(Bytes::copy_from_slice(&frame)).unwrap().len(),
            MAX_REQUEST_BYTES
        );
        let mut combined = frame;
        combined.extend(zstd::stream::encode_all(&b"y"[..], 1).unwrap());
        assert_eq!(
            decode_zstd(combined.into()).unwrap_err(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
    }
}
