//! Native single-owner Castle synchronization.
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fmt,
    path::{Path, PathBuf},
    str::FromStr,
};

pub const MAX_FILE: usize = 10 * 1024 * 1024;
pub const MAX_TOTAL: usize = 100 * 1024 * 1024;
pub const MAX_FILES: usize = 1000;

pub fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn protected_name(name: &str) -> bool {
    ["soul.md", "identity.md", "ward.toml"]
        .iter()
        .any(|protected| name.eq_ignore_ascii_case(protected))
}

/// Identity or policy content rejected by Castle path validation.
/// Consumers can downcast the validation error to preserve the refusal code.
#[derive(Debug)]
pub struct ProtectedPath(String);

impl ProtectedPath {
    pub const CODE: &'static str = "host_protected_path";
}

impl fmt::Display for ProtectedPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unsupported Castle path: {:?}", self.0)
    }
}

impl std::error::Error for ProtectedPath {}

/// Names that are never Castle content, compared without ASCII case at every
/// depth. A familiar's `SOUL.md` and `IDENTITY.md` and a Ward's `ward.toml`
/// are identity and policy for the Coven daemon: a peer must not be able to
/// write them, and they must not leave the machine through a Castle.
pub fn excluded(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".", "~", "credentials", "secrets", "token", "id_"]
        .iter()
        .any(|p| lower.starts_with(p))
        || matches!(
            lower.as_str(),
            "node_modules" | "__pycache__" | "vendor" | "target" | "cache" | "caches"
        )
        || protected_name(name)
        || [
            ".key", ".pem", ".p12", ".pfx", ".ppk", ".kdbx", ".tmp", ".temp", ".swp", ".part",
            ".bak", ".sqlite", ".db", "~",
        ]
        .iter()
        .any(|s| lower.ends_with(s))
}

fn reserved_device(stem: &str) -> bool {
    matches!(stem, "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|prefix| {
            stem.strip_prefix(prefix)
                .is_some_and(|s| matches!(s.as_bytes(), [b'1'..=b'9']))
        })
}

/// A canonical identifier shared by local folder names, private state and peer routes.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct CastleId(String);

impl Default for CastleId {
    fn default() -> Self {
        Self("demo".into())
    }
}

impl FromStr for CastleId {
    type Err = anyhow::Error;
    fn from_str(id: &str) -> Result<Self> {
        ensure!(
            (1..=63).contains(&id.len())
                && id.as_bytes()[0].is_ascii_lowercase()
                && id
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                && !id.ends_with('-')
                && !reserved_device(id),
            "invalid Castle ID: use 1–63 lowercase ASCII letters, digits or hyphens, starting with a letter and ending with a letter or digit; reserved device names are unavailable"
        );
        Ok(Self(id.into()))
    }
}

impl fmt::Display for CastleId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl CastleId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn state_dir(&self, base: &Path) -> PathBuf {
        if self.0 == "demo" {
            base.to_owned()
        } else {
            base.join("castles").join(&self.0)
        }
    }

    fn route(&self) -> String {
        format!("/v1/castles/{self}/files")
    }
}

pub fn validate_path(path: &str) -> Result<()> {
    let parts: Vec<_> = path.split('/').collect();
    ensure!(
        path.len() <= 512
            && (2..=16).contains(&parts.len())
            && matches!(parts[0], "files" | "results"),
        "unsupported Castle path: {path:?}"
    );
    for part in &parts[1..] {
        if protected_name(part) {
            return Err(ProtectedPath(path.to_owned()).into());
        }
        let stem = part.split('.').next().unwrap_or_default();
        ensure!(
            !part.is_empty()
                && part.len() <= 120
                && !excluded(part)
                && !reserved_device(stem)
                && !part.ends_with('.')
                && part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"_-.".contains(&c)),
            "unsupported Castle path: {path:?}"
        );
    }
    Ok(())
}

mod client;
pub mod folder;
pub mod peer;
pub use client::Client;

pub fn peer_command(
    command: &str,
    url: &str,
    token_file: &Path,
    path: Option<&str>,
    source: Option<&Path>,
) -> Result<Vec<u8>> {
    peer_command_for(&CastleId::default(), command, url, token_file, path, source)
}

pub fn peer_command_for(
    castle: &CastleId,
    command: &str,
    url: &str,
    token_file: &Path,
    path: Option<&str>,
    source: Option<&Path>,
) -> Result<Vec<u8>> {
    use anyhow::Context;
    let path = if command == "demo-result" {
        "results/hello-from-host.md"
    } else {
        path.context("a Castle path is required")?
    };
    validate_path(path)?;
    let mut peer = peer::Peer::for_castle(castle, url, folder::token_from(token_file)?, None)?;
    let inventory = peer.inventory()?;
    let current = inventory.get(path);
    if command == "get" {
        return peer.download(path, current.context("file not on host")?);
    }
    let data = match command {
        "put" => folder::read_external(source.context("source file is required")?, MAX_FILE)?,
        "demo-result" => format!("# Hello from Coven Host\n\nCastle: `{castle}`\n\nDemo message: this artifact came from the host, not a live agent.\n").into_bytes(),
        _ => anyhow::bail!("unknown peer operation"),
    };
    if let Some(item) = current
        && peer.download(path, item)? == data
    {
        return Ok(format!("{path}: already current (revision {})\n", item.revision).into_bytes());
    }
    let expected = current.map_or(0, |item| item.revision);
    peer.upload(path, &data, expected, None)?;
    Ok(format!(
        "{path}: revision {}, SHA-256 {}\n",
        expected + 1,
        digest(&data)
    )
    .into_bytes())
}
