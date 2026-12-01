//! Local host identity and trusted peer store (ADR-0022).
//!
//! For M1, the host's static X25519 keypair and trusted peer list live in
//! user-private files (`0700` directory, `0600` files on Unix) rather than an
//! OS keyring so headless daemons, VMs, and CI work without D-Bus Secret Service
//! prompts. Key buffers read from or written to disk are zeroized on drop.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use libretab_proto::noise::LocalKeypair;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

const STORE_VERSION: u16 = 1;
const KEY_FILE_NAME: &str = "host.key";
const PEERS_FILE_NAME: &str = "peers.bin";
const MAX_PEERS_FILE_BYTES: usize = 1024 * 1024;

/// Resolve the default per-user LibreTab data directory.
///
/// Respects `LIBRETAB_DATA_DIR`, then `$XDG_DATA_HOME/libretab` (or
/// `$HOME/.local/share/libretab`) on Unix and `%LOCALAPPDATA%\LibreTab` on
/// Windows.
///
/// # Errors
/// Returns [`StoreError::MissingDataDir`] if no suitable environment variable is set.
pub fn default_data_dir() -> Result<PathBuf, StoreError> {
    if let Some(dir) = std::env::var_os("LIBRETAB_DATA_DIR").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(dir));
    }

    #[cfg(unix)]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(xdg).join("libretab"));
        }
        if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(home).join(".local/share/libretab"));
        }
    }

    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(local).join("LibreTab"));
        }
    }

    Err(StoreError::MissingDataDir)
}

/// Errors from [`TrustStore`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StoreError {
    /// Could not determine a per-user data directory from environment variables.
    #[error("cannot determine LibreTab data directory; set LIBRETAB_DATA_DIR or HOME")]
    MissingDataDir,

    /// An existing directory or key file allows group or world access on Unix.
    #[error("insecure permissions on {path}: mode {mode:#o} (expected owner-only access)")]
    InsecurePermissions {
        /// Path that failed the permission check.
        path: PathBuf,
        /// Observed Unix mode bits.
        mode: u32,
    },

    /// The stored key file is malformed.
    #[error("corrupt host key file {path}: {reason}")]
    CorruptKeyFile {
        /// Path to the key file.
        path: PathBuf,
        /// Description of the format mismatch.
        reason: &'static str,
    },

    /// The stored peer list is malformed or from an unknown schema version.
    #[error("corrupt peer store {path}: {reason}")]
    CorruptPeerStore {
        /// Path to the peer store file.
        path: PathBuf,
        /// Description of the decode failure.
        reason: String,
    },

    /// Generating the initial host X25519 keypair failed.
    #[error("failed to generate host keypair: {0}")]
    Keygen(#[from] libretab_proto::Error),

    /// An unpair selector matched zero or multiple paired devices.
    #[error("{0}")]
    Selector(String),

    /// Underlying filesystem I/O error.
    #[error("key store I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// A paired tablet remembered by the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedPeer {
    /// Tablet's Noise static X25519 public key.
    pub public_key: [u8; 32],
    /// Human-readable device name from its `Hello` payload.
    pub name: String,
    /// Last ADB serial seen for this tablet, if paired or connected over ADB.
    pub adb_serial: Option<String>,
    /// Unix timestamp in seconds when pairing was confirmed.
    pub paired_at_unix_s: u64,
}

impl TrustedPeer {
    /// Lowercase hex encoding of [`Self::public_key`].
    #[must_use]
    pub fn public_key_hex(&self) -> String {
        hex::encode(self.public_key)
    }

    /// Short fingerprint (first 8 hex characters) suitable for UI display.
    #[must_use]
    pub fn fingerprint(&self) -> String {
        hex::encode(&self.public_key[..4])
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedPeers {
    version: u16,
    peers: Vec<TrustedPeer>,
}

/// Persistent host keypair and trusted peer list.
pub struct TrustStore {
    dir: PathBuf,
    host_keypair: LocalKeypair,
    peers: Vec<TrustedPeer>,
}

impl fmt::Debug for TrustStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TrustStore")
            .field("dir", &self.dir)
            .field(
                "host_public_key",
                &hex::encode(self.host_keypair.public_key()),
            )
            .field("peer_count", &self.peers.len())
            .finish_non_exhaustive()
    }
}

impl TrustStore {
    /// Open (or initialize) the store in `dir`.
    ///
    /// # Errors
    /// Returns [`StoreError`] if permissions are overly permissive, existing
    /// files are corrupt, or key generation / I/O fails.
    pub fn open(dir: impl AsRef<Path>) -> Result<Self, StoreError> {
        let dir = dir.as_ref().to_path_buf();
        ensure_private_dir(&dir)?;

        let key_path = dir.join(KEY_FILE_NAME);
        let host_keypair = load_or_create_keypair(&key_path)?;

        let peers_path = dir.join(PEERS_FILE_NAME);
        let peers = load_peers(&peers_path)?;

        Ok(Self {
            dir,
            host_keypair,
            peers,
        })
    }

    /// Directory backing this store.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The host's long-term Noise X25519 keypair.
    #[must_use]
    pub const fn host_keypair(&self) -> &LocalKeypair {
        &self.host_keypair
    }

    /// All currently trusted tablets.
    #[must_use]
    pub fn peers(&self) -> &[TrustedPeer] {
        &self.peers
    }

    /// Look up a trusted tablet by its static X25519 public key.
    #[must_use]
    pub fn find_by_key(&self, public_key: &[u8; 32]) -> Option<&TrustedPeer> {
        self.peers.iter().find(|p| &p.public_key == public_key)
    }

    /// Look up a trusted tablet by its last known ADB serial.
    #[must_use]
    pub fn find_by_serial(&self, serial: &str) -> Option<&TrustedPeer> {
        self.peers
            .iter()
            .find(|p| p.adb_serial.as_deref() == Some(serial))
    }

    /// Find a unique peer by full hex key, hex key prefix (>= 4 hex chars),
    /// ADB serial, or exact device name.
    ///
    /// # Errors
    /// Returns [`StoreError::Selector`] if zero or multiple peers match.
    pub fn find_by_selector(&self, selector: &str) -> Result<&TrustedPeer, StoreError> {
        let trimmed = selector.trim();
        if trimmed.is_empty() {
            return Err(StoreError::Selector("empty peer selector".into()));
        }

        let lower = trimmed.to_ascii_lowercase();
        let mut matches: Vec<&TrustedPeer> = self
            .peers
            .iter()
            .filter(|peer| {
                let hex_key = peer.public_key_hex();
                hex_key == lower
                    || (lower.len() >= 4
                        && lower.bytes().all(|b| b.is_ascii_hexdigit())
                        && hex_key.starts_with(&lower))
                    || peer.adb_serial.as_deref() == Some(trimmed)
                    || peer.name == trimmed
            })
            .collect();

        match matches.len() {
            0 => Err(StoreError::Selector(format!(
                "no paired device matches {trimmed:?}"
            ))),
            1 => Ok(matches.remove(0)),
            n => Err(StoreError::Selector(format!(
                "selector {trimmed:?} is ambiguous ({n} paired devices match)"
            ))),
        }
    }

    /// Add or update a trusted peer and persist the peer list atomically.
    ///
    /// # Errors
    /// Returns [`StoreError`] if writing the peer list fails.
    pub fn trust_peer(&mut self, peer: TrustedPeer) -> Result<(), StoreError> {
        if let Some(existing) = self
            .peers
            .iter_mut()
            .find(|p| p.public_key == peer.public_key)
        {
            *existing = peer;
        } else {
            self.peers.push(peer);
        }
        self.persist_peers()
    }

    /// Update the remembered ADB serial for an already-trusted peer if it changed.
    ///
    /// # Errors
    /// Returns [`StoreError`] if persisting the updated peer list fails.
    pub fn record_adb_serial(
        &mut self,
        public_key: &[u8; 32],
        serial: &str,
    ) -> Result<(), StoreError> {
        if let Some(peer) = self.peers.iter_mut().find(|p| &p.public_key == public_key) {
            if peer.adb_serial.as_deref() != Some(serial) {
                peer.adb_serial = Some(serial.to_owned());
                self.persist_peers()?;
            }
        }
        Ok(())
    }

    /// Remove a trusted peer by static public key. Returns `true` if it existed.
    ///
    /// # Errors
    /// Returns [`StoreError`] if persisting the updated peer list fails.
    pub fn revoke_peer(&mut self, public_key: &[u8; 32]) -> Result<bool, StoreError> {
        let before = self.peers.len();
        self.peers.retain(|p| &p.public_key != public_key);
        if self.peers.len() == before {
            return Ok(false);
        }
        self.persist_peers()?;
        Ok(true)
    }

    fn persist_peers(&self) -> Result<(), StoreError> {
        let payload = PersistedPeers {
            version: STORE_VERSION,
            peers: self.peers.clone(),
        };
        let encoded =
            postcard::to_allocvec(&payload).map_err(|err| StoreError::CorruptPeerStore {
                path: self.dir.join(PEERS_FILE_NAME),
                reason: err.to_string(),
            })?;
        write_private_file(&self.dir.join(PEERS_FILE_NAME), &encoded)
    }
}

/// Current Unix timestamp in seconds (0 if system clock predates the Unix epoch).
#[must_use]
pub fn now_unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn ensure_private_dir(dir: &Path) -> Result<(), StoreError> {
    if dir.exists() {
        check_private_mode(dir)?;
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn load_or_create_keypair(path: &Path) -> Result<LocalKeypair, StoreError> {
    if path.exists() {
        check_private_mode(path)?;
        let mut raw = Zeroizing::new(Vec::with_capacity(64));
        File::open(path)?.take(65).read_to_end(&mut raw)?;
        if raw.len() != 64 {
            return Err(StoreError::CorruptKeyFile {
                path: path.to_path_buf(),
                reason: "expected 64 bytes (private || public)",
            });
        }
        let mut private = [0u8; 32];
        let mut public = [0u8; 32];
        private.copy_from_slice(&raw[..32]);
        public.copy_from_slice(&raw[32..64]);
        let pair = LocalKeypair::from_parts(private, public);
        // Zeroize the stack copy of the private key immediately.
        zeroize::Zeroize::zeroize(&mut private);
        return Ok(pair);
    }

    let pair = LocalKeypair::generate()?;
    let mut raw = Zeroizing::new([0u8; 64]);
    raw[..32].copy_from_slice(pair.private_key());
    raw[32..64].copy_from_slice(&pair.public_key());
    write_private_file(path, &raw[..])?;
    Ok(pair)
}

fn load_peers(path: &Path) -> Result<Vec<TrustedPeer>, StoreError> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    check_private_mode(path)?;
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_PEERS_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_PEERS_FILE_BYTES {
        return Err(StoreError::CorruptPeerStore {
            path: path.to_path_buf(),
            reason: "peer store exceeds 1 MiB limit".into(),
        });
    }
    let decoded: PersistedPeers =
        postcard::from_bytes(&bytes).map_err(|err| StoreError::CorruptPeerStore {
            path: path.to_path_buf(),
            reason: err.to_string(),
        })?;
    if decoded.version != STORE_VERSION {
        return Err(StoreError::CorruptPeerStore {
            path: path.to_path_buf(),
            reason: format!("unsupported store version {}", decoded.version),
        });
    }
    Ok(decoded.peers)
}

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let tmp_name = format!(
        ".{}.tmp.{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("libretab"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);

    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let mut file = opts.open(&tmp_path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);

    fs::rename(&tmp_path, path)?;

    // Persist the rename itself, not just the file contents, so a crash cannot
    // leave the old key/peer list in place after we reported success.
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        File::open(parent)?.sync_all()?;
    }
    Ok(())
}

#[cfg(unix)]
fn check_private_mode(path: &Path) -> Result<(), StoreError> {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(path)?.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(StoreError::InsecurePermissions {
            path: path.to_path_buf(),
            mode,
        });
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_private_mode(_path: &Path) -> Result<(), StoreError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("libretab-store-test-{name}-{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn creates_reloads_and_revokes_keys_and_peers() {
        let dir = temp_dir("roundtrip");
        let mut store = TrustStore::open(&dir).expect("open");
        let host_pub = store.host_keypair().public_key();

        let peer = TrustedPeer {
            public_key: [0xAB; 32],
            name: "Galaxy Tab S6 Lite".into(),
            adb_serial: Some("R52N123456".into()),
            paired_at_unix_s: 1_700_000_000,
        };
        store.trust_peer(peer.clone()).expect("trust");
        drop(store);

        let mut reloaded = TrustStore::open(&dir).expect("reload");
        assert_eq!(reloaded.host_keypair().public_key(), host_pub);
        assert_eq!(reloaded.peers(), &[peer]);
        assert!(reloaded.find_by_selector("ababab").is_ok());
        assert!(reloaded.find_by_selector("Galaxy Tab S6 Lite").is_ok());

        assert!(reloaded.revoke_peer(&[0xAB; 32]).expect("revoke"));
        assert!(!reloaded.revoke_peer(&[0xAB; 32]).expect("revoke again"));
        assert!(reloaded.peers().is_empty());

        let reloaded_again = TrustStore::open(&dir).expect("reload empty");
        assert!(reloaded_again.peers().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_world_readable_key_file() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_dir("perms");
        let store = TrustStore::open(&dir).expect("open");
        drop(store);

        let key_path = dir.join(KEY_FILE_NAME);
        fs::set_permissions(&key_path, fs::Permissions::from_mode(0o644)).expect("chmod");

        let err = TrustStore::open(&dir).expect_err("must reject 0644");
        assert!(matches!(err, StoreError::InsecurePermissions { .. }));

        let _ = fs::remove_dir_all(&dir);
    }
}
