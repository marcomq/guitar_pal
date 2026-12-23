//! The QR code pins the Mac's CURVE public key. Private keys stay on their device.
use super::protocol::Version;
use anyhow::{Context, Result, ensure};
use mq_bridge::endpoints::zeromq::curve;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// This device's CURVE key pair, as Z85.
pub(super) struct Keys {
    pub secret: String,
    pub public: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Invitation {
    #[serde(default)]
    pub version: Option<Version>,
    pub address: std::net::SocketAddrV4,
    pub server_key: String,
    pub token: String,
}

pub(super) fn nonce() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

pub(super) fn save(path: &Path, value: &impl Serialize) -> Result<()> {
    save_bytes(path, &serde_json::to_vec(value)?)
}

fn save_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

impl Keys {
    pub fn load(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join("identity.key");
        if path.try_exists()? {
            return Self::from_secret(std::fs::read_to_string(path)?);
        }
        let secret = curve::generate_secret_z85();
        save_bytes(&path, secret.as_bytes())?;
        Self::from_secret(secret)
    }

    fn from_secret(secret: String) -> Result<Self> {
        let public = curve::public_from_secret_z85(&secret).context("Invalid device key")?;
        Ok(Self { secret, public })
    }
}

pub fn qr(text: &str) -> Vec<u8> {
    let Ok(code) = qrcode::QrCode::new(text) else { return vec![] };
    let size = code.width() + 8;
    let mut pixels = vec![255; size * size];
    for (i, c) in code.into_colors().iter().enumerate() {
        if *c == qrcode::Color::Dark {
            pixels[(i / (size - 8) + 4) * size + i % (size - 8) + 4] = 0;
        }
    }
    pixels
}

pub fn scan(width: usize, pixels: &[u8]) -> Option<String> {
    if width == 0 || !pixels.len().is_multiple_of(width) || pixels.len() < width || pixels.len() > 16_777_216 {
        return None;
    }
    let mut image =
        rqrr::PreparedImage::prepare_from_greyscale(width, pixels.len() / width, |x, y| pixels[y * width + x]);
    image.detect_grids().into_iter().find_map(|grid| grid.decode().ok().map(|(_, text)| text))
}

impl Invitation {
    pub fn parse(text: &str) -> Result<Self> {
        ensure!(text.len() < 4096, "Invalid invitation");
        let invite: Self = serde_json::from_str(text)?;
        invite
            .version
            .ok_or_else(|| anyhow::anyhow!("Unversioned invitation. Update the Mac and generate a new QR code"))?
            .check_peer()?;
        ensure!(
            invite.token.len() == 32 && curve::validate_public_z85(&invite.server_key).is_ok(),
            "Invalid invitation"
        );
        Ok(invite)
    }
}
