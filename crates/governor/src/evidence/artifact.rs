use super::*;
use aes_gcm::{
    aead::{Aead, Payload},
    Aes256Gcm, KeyInit, Nonce,
};
const FORMAT: &[u8] = b"KORG-AES256GCM-v1\0";
const LIMIT: usize = 16 * 1024 * 1024;
fn read(path: &Path, max: usize) -> Result<Zeroizing<Vec<u8>>> {
    let mut data = Zeroizing::new(Vec::new());
    File::open(path)?
        .take((max + 1) as u64)
        .read_to_end(&mut data)?;
    ensure!(data.len() <= max, "artifact too large");
    Ok(data)
}
fn ciphertext(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    let data = read(path, LIMIT + FORMAT.len() + 28)?;
    ensure!(
        data.starts_with(FORMAT) && data.len() >= FORMAT.len() + 28,
        "invalid artifact envelope"
    );
    Ok(data)
}
pub(super) fn commit(path: &Path) -> Result<String> {
    Ok(hex::encode(Sha256::digest(&*ciphertext(path)?)))
}
pub(super) fn crypt(encrypt: bool, key: &Path, input: &Path, output: &Path) -> Result<()> {
    let k = keyfile(key)?;
    let cipher = Aes256Gcm::new((&*k).into());
    if encrypt {
        let data = read(input, LIMIT)?;
        let mut nonce = [0; 12];
        OsRng.fill_bytes(&mut nonce);
        let mut out = FORMAT.to_vec();
        out.extend(nonce);
        out.extend(
            cipher
                .encrypt(
                    (&nonce).into(),
                    Payload {
                        msg: &data,
                        aad: FORMAT,
                    },
                )
                .map_err(|_| anyhow::anyhow!("encryption failed"))?,
        );
        persist(output, &out, false)
    } else {
        let data = ciphertext(input)?;
        let (nonce, msg) = data[FORMAT.len()..].split_at(12);
        let plaintext = Zeroizing::new(
            cipher
                .decrypt(Nonce::from_slice(nonce), Payload { msg, aad: FORMAT })
                .map_err(|_| anyhow::anyhow!("artifact authentication failed"))?,
        );
        persist(output, &plaintext, false)
    }
}
