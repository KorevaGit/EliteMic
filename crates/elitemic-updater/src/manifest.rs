//! The signed release manifest on the channel, the same format as EliteSIP and EliteRec
//! (`ReleaseManifest.cs`): an envelope `{"payload": base64, "signature": base64}`, Ed25519 over
//! the payload bytes, the payload holding format, version, url, sha256, size, published_at,
//! notes. EliteMic has its own signing key, so a manifest of another product does not pass.

use anyhow::{anyhow, bail, ensure, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use elitemic_host::update::{package_key, parse_version};
use serde::Deserialize;

pub const SUPPORTED_FORMAT: u32 = 1;

#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    pub version: [u32; 3],
    pub version_text: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub notes: String,
}

#[derive(Deserialize)]
struct Envelope {
    payload: Option<String>,
    signature: Option<String>,
}

#[derive(Deserialize)]
struct Wire {
    #[serde(default)]
    format: u32,
    version: Option<String>,
    url: Option<String>,
    sha256: Option<String>,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    notes: Option<String>,
}

pub fn public_key(base64: &str) -> Result<VerifyingKey> {
    let bytes: [u8; 32] = STANDARD.decode(base64.trim())?.try_into().map_err(|_| anyhow!("испорченный открытый ключ"))?;
    VerifyingKey::from_bytes(&bytes).map_err(|_| anyhow!("испорченный открытый ключ"))
}

/// The key file holds the 32-byte seed in base64 (0600, outside Git).
pub fn signing_key(base64: &str) -> Result<SigningKey> {
    let bytes: [u8; 32] = STANDARD.decode(base64.trim())?.try_into().map_err(|_| anyhow!("испорченный закрытый ключ"))?;
    Ok(SigningKey::from_bytes(&bytes))
}

pub fn public_of(key: &SigningKey) -> String {
    STANDARD.encode(key.verifying_key().as_bytes())
}

pub fn sign(payload: &[u8], key: &SigningKey) -> String {
    let signature = key.sign(payload);
    serde_json::json!({ "payload": STANDARD.encode(payload), "signature": STANDARD.encode(signature.to_bytes()) }).to_string()
}

/// Checks the signature and every field. Anything off is an error, never a partial manifest.
pub fn verified(data: &[u8], key: &VerifyingKey) -> Result<Manifest> {
    let envelope: Envelope = serde_json::from_slice(data).map_err(|_| anyhow!("конверт манифеста не разбирается"))?;
    let payload = STANDARD
        .decode(envelope.payload.ok_or_else(|| anyhow!("в конверте нет payload"))?)
        .map_err(|_| anyhow!("конверт не в base64"))?;
    let signature = STANDARD
        .decode(envelope.signature.ok_or_else(|| anyhow!("в конверте нет подписи"))?)
        .map_err(|_| anyhow!("конверт не в base64"))?;
    let signature = Signature::from_slice(&signature).map_err(|_| anyhow!("подпись не сошлась"))?;
    key.verify_strict(&payload, &signature).map_err(|_| anyhow!("подпись не сошлась"))?;

    let wire: Wire = serde_json::from_slice(&payload).map_err(|_| anyhow!("манифест не разбирается"))?;
    let (Some(version_text), Some(url), Some(sha256)) = (wire.version, wire.url, wire.sha256) else {
        bail!("в манифесте нет версии, адреса или отпечатка");
    };
    ensure!(wire.format <= SUPPORTED_FORMAT, "формат манифеста {} новее понятного ({SUPPORTED_FORMAT})", wire.format);
    let version = parse_version(&version_text).filter(|_| !version_text.contains(['-', '+', '~'])).ok_or_else(|| anyhow!("версия — не три числа"))?;
    // Only https: the address is signed, the way to the package is not.
    ensure!(url.starts_with("https://"), "адрес пакета не https");
    ensure!(sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit()), "отпечаток — не SHA-256");
    Ok(Manifest { version, version_text, url, sha256: sha256.to_ascii_lowercase(), size: wire.size, notes: wire.notes.unwrap_or_default() })
}

fn origin(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    Some(&url[..8 + rest.find('/').unwrap_or(rest.len())])
}

impl Manifest {
    /// The package is on the manifest's own host (the Basic pair is shared - never give it to
    /// another host) and is exactly EliteMic's package in EliteMic's directory.
    pub fn is_served_from(&self, manifest_url: &str) -> bool {
        let same_host = origin(&self.url).zip(origin(manifest_url)).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b));
        same_host && origin(&self.url).is_some_and(|o| self.url[o.len()..] == format!("/{}", package_key(&self.version_text)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANNEL: &str = "https://update.elitesip.vip:8081/releases/elitemic/linux/current.json";

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn payload(version: &str, url: &str) -> Vec<u8> {
        serde_json::json!({"format": 1, "version": version, "url": url, "sha256": "ab".repeat(32), "size": 10, "published_at": "2026-11-23T10:00:00Z", "notes": "n"})
            .to_string()
            .into_bytes()
    }

    #[test]
    fn accepts_a_signed_manifest() {
        let url = &format!("https://update.elitesip.vip:8081/{}", package_key("0.2.0"));
        let m = verified(sign(&payload("0.2.0", url)).as_bytes(), &key(1).verifying_key()).unwrap();
        assert_eq!(m.version, [0, 2, 0]);
        assert!(m.is_served_from(&format!("https://update.elitesip.vip:8081/{}", elitemic_host::update::manifest_key())));
    }

    fn sign(payload: &[u8]) -> String {
        super::sign(payload, &key(1))
    }

    #[test]
    fn rejects_foreign_key_and_tampering() {
        let url = "https://update.elitesip.vip:8081/releases/elitemic/linux/EliteMic-0.2.0.deb";
        let envelope = sign(&payload("0.2.0", url));
        assert!(verified(envelope.as_bytes(), &key(2).verifying_key()).is_err(), "another product's key");
        let mut wire: serde_json::Value = serde_json::from_str(&envelope).unwrap();
        wire["payload"] = STANDARD.encode(payload("9.9.9", url)).into();
        assert!(verified(wire.to_string().as_bytes(), &key(1).verifying_key()).is_err(), "payload swapped under the signature");
    }

    #[test]
    fn rejects_bad_fields() {
        let k = key(1).verifying_key();
        assert!(verified(sign(&payload("0.2.0", "http://update.elitesip.vip:8081/releases/elitemic/linux/EliteMic-0.2.0.deb")).as_bytes(), &k).is_err());
        assert!(verified(sign(&payload("0.2", "https://x/releases/elitemic/linux/EliteMic-0.2.deb")).as_bytes(), &k).is_err());
        assert!(verified(sign(&payload("0.2.0-rc1", "https://x/y")).as_bytes(), &k).is_err());
        assert!(verified(b"not json", &k).is_err());
    }

    #[test]
    fn package_must_be_elitemics_on_the_same_host() {
        let k = key(1).verifying_key();
        let m = |url: &str| verified(sign(&payload("0.2.0", url)).as_bytes(), &k).unwrap();
        assert!(!m("https://evil.example/releases/elitemic/linux/EliteMic-0.2.0.deb").is_served_from(CHANNEL));
        assert!(!m("https://update.elitesip.vip:8081/releases/linux/EliteSIP-0.2.0.deb").is_served_from(CHANNEL));
        assert!(!m("https://update.elitesip.vip:8081/releases/elitemic/linux/EliteMic-0.3.0.deb").is_served_from(CHANNEL));
        assert!(!m("https://update.elitesip.vip:8082/releases/elitemic/linux/EliteMic-0.2.0.deb").is_served_from(CHANNEL));
    }
}
