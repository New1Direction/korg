//! Signed JSON has one interpretation. Reject duplicate keys and non-integer numbers
//! before handing a value to a typed schema or Korg canonicalization.
use super::*;
use serde::de::{Error, MapAccess, SeqAccess, Visitor};
use std::{fmt, io::ErrorKind, os::fd::AsRawFd, time::Instant};

struct Unique(Value);
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Json;
        impl<'de> Visitor<'de> for Json {
            type Value = Unique;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("unambiguous integer-domain JSON")
            }
            fn visit_unit<E: Error>(self) -> std::result::Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
            fn visit_bool<E: Error>(self, v: bool) -> std::result::Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_i64<E: Error>(self, v: i64) -> std::result::Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_u64<E: Error>(self, v: u64) -> std::result::Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_str<E: Error>(self, v: &str) -> std::result::Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Unique, A::Error> {
                let mut items = Vec::new();
                while let Some(Unique(item)) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Unique(Value::Array(items)))
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Unique, A::Error> {
                let mut obj = serde_json::Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    if obj.contains_key(&key) {
                        return Err(A::Error::custom("duplicate JSON field"));
                    }
                    obj.insert(key, map.next_value::<Unique>()?.0);
                }
                Ok(Unique(Value::Object(obj)))
            }
        }
        d.deserialize_any(Json)
    }
}
pub(super) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    ensure!(
        bytes.len() as u64 <= MAX_WIRE,
        "evidence document too large"
    );
    let Unique(v) = serde_json::from_slice(bytes)?;
    if let Some(e) = korg_ledger::canon_domain_error(&v) {
        anyhow::bail!(e)
    }
    Ok(serde_json::from_value(v)?)
}
fn ready(s: &UnixStream, events: libc::c_short, until: Instant) -> Result<()> {
    loop {
        let left = until.saturating_duration_since(Instant::now());
        ensure!(!left.is_zero(), "witness communication deadline exceeded");
        let mut fd = libc::pollfd {
            fd: s.as_raw_fd(),
            events,
            revents: 0,
        };
        let result = unsafe { libc::poll(&mut fd, 1, left.as_millis().max(1) as i32) };
        if result > 0 {
            return Ok(());
        }
        if result < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() != ErrorKind::Interrupted {
                return Err(error.into());
            }
        }
    }
}
pub(super) fn send(s: &mut UnixStream, mut bytes: &[u8]) -> Result<()> {
    s.set_nonblocking(true)?;
    let end = Instant::now() + Duration::from_secs(5);
    while !bytes.is_empty() {
        ready(s, libc::POLLOUT, end)?;
        match s.write(bytes) {
            Ok(0) => anyhow::bail!("witness connection closed"),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                continue
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
pub(super) fn receive(s: &mut UnixStream) -> Result<Vec<u8>> {
    s.set_nonblocking(true)?;
    let end = Instant::now() + Duration::from_secs(5);
    let mut bytes = Vec::new();
    let mut buf = [0; 8192];
    loop {
        ready(s, libc::POLLIN, end)?;
        let n = match s.read(&mut buf) {
            Ok(n) => n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                continue
            }
            Err(e) => return Err(e.into()),
        };
        if n == 0 {
            return Ok(bytes);
        }
        ensure!(
            (bytes.len() + n) as u64 <= MAX_WIRE,
            "oversize witness message"
        );
        bytes.extend_from_slice(&buf[..n]);
    }
}
