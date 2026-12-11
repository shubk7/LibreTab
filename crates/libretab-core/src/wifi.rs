//! Wi-Fi transport: a plain TCP stream plus mDNS discovery.
//!
//! The protocol does not care how the bytes travel (ADR-0005), so a Wi-Fi
//! session is the same Noise handshake and framing over a `TcpStream` that the
//! ADB transport already uses. What Wi-Fi adds is *finding* the tablet: the
//! Android app registers a DNS-SD service with [`NsdManager`] and the host
//! browses for it here.
//!
//! Service contract (ADR-0035):
//!
//! - type `_libretab._tcp.local.`
//! - TXT `v`  protocol version (`major.minor`), informational
//! - TXT `fp` the tablet's static X25519 key as 64 lowercase hex characters
//! - TXT `name` a human-readable device name
//!
//! The advertised port is the TCP port the app is listening on, so the same
//! string the host shows (`address:port`) is what it dials. The `fp` record is
//! what lets the host pick the right stored key *before* the Noise `IK`
//! handshake: without it the initiator cannot name the peer key, and trying
//! every stored key would leak which tablets the host knows to any observer.
//!
//! [`NsdManager`]: https://developer.android.com/reference/android/net/nsd/NsdManager

use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use mdns_sd::{ResolvedService, ServiceDaemon, ServiceEvent, ServiceInfo};

/// DNS-SD service type advertised by the Android app.
pub const SERVICE_TYPE: &str = "_libretab._tcp.local.";

/// TXT key carrying the protocol version.
pub const TXT_VERSION: &str = "v";

/// TXT key carrying the tablet's static public key as 64 hex characters.
pub const TXT_FINGERPRINT: &str = "fp";

/// TXT key carrying a human-readable device name.
pub const TXT_NAME: &str = "name";

/// How long a TCP connect may take before the caller gives up.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Errors from mDNS setup.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WifiError {
    /// The mDNS daemon could not start or the browser could not be created.
    #[error("mDNS error: {0}")]
    Mdns(#[from] mdns_sd::Error),

    /// The background event thread could not be spawned.
    #[error("could not start the mDNS thread: {0}")]
    Thread(#[from] io::Error),
}

/// One tablet currently advertising the LibreTab service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabletAdvert {
    /// Escaped DNS-SD full name, used to remove the entry when it disappears.
    pub fullname: String,
    /// Unescaped instance name (the label shown in the app).
    pub instance: String,
    /// mDNS host name (for example `tab.local.`).
    pub host: String,
    /// Address the host should dial.
    pub address: SocketAddr,
    /// Tablet static key from the `fp` TXT record, when it parsed.
    pub public_key: Option<[u8; 32]>,
    /// Device name from the `name` TXT record, or the instance name.
    pub device_name: String,
    /// Protocol version from the `v` TXT record, when present.
    pub version: Option<String>,
}

impl TabletAdvert {
    /// Stable selector shown to clients and passed back to `Pair`/`Connect`.
    ///
    /// The advertised port is part of it because the app binds an ephemeral
    /// one, so `192.168.1.5:45123` is the whole address.
    #[must_use]
    pub fn id(&self) -> String {
        self.address.to_string()
    }

    /// Short fingerprint for display (first four key bytes), or `"-"`.
    ///
    /// Matches [`crate::TrustedPeer::fingerprint`] so a discovered tablet can be
    /// compared with the paired-device list.
    #[must_use]
    pub fn fingerprint(&self) -> String {
        self.public_key
            .map_or_else(|| "-".to_owned(), |key| hex::encode(&key[..4]))
    }

    /// Build an advert from a resolved DNS-SD record, or `None` when the record
    /// has no usable address or port.
    #[must_use]
    pub fn from_resolved(service: &ResolvedService) -> Option<Self> {
        let address = SocketAddr::new(preferred_address(service)?, service.get_port());
        if address.port() == 0 {
            return None;
        }
        let fullname = service.get_fullname().to_owned();
        let instance = mdns_sd::instance_name_unescaped(&fullname);
        let device_name = service
            .get_property_val_str(TXT_NAME)
            .filter(|name| !name.is_empty())
            .map_or_else(|| instance.clone(), str::to_owned);
        let public_key = service
            .get_property_val_str(TXT_FINGERPRINT)
            .and_then(parse_public_key);
        Some(Self {
            fullname,
            instance,
            host: service.get_hostname().to_owned(),
            address,
            public_key,
            device_name,
            version: service.get_property_val_str(TXT_VERSION).map(str::to_owned),
        })
    }
}

/// Pick a dialable address, preferring IPv4 and skipping loopback first.
///
/// Tablets commonly publish an IPv4 address and a link-local IPv6 address; the
/// link-local one needs a scope id the caller does not have, and loopback only
/// shows up in tests. Falling back to whatever is present keeps odd setups
/// working instead of hiding the tablet. Equal ranks pick the lower address so
/// a tablet with several interfaces (Wi-Fi plus a VPN, say) does not change the
/// row and the dial target between two discoveries.
fn preferred_address(service: &ResolvedService) -> Option<IpAddr> {
    let mut best: Option<(u8, IpAddr)> = None;
    for scoped in service.get_addresses() {
        let ip = scoped.to_ip_addr();
        let rank = match ip {
            IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_link_local() => 0,
            IpAddr::V4(v4) if !v4.is_loopback() => 1,
            IpAddr::V6(v6) if !v6.is_loopback() && !is_ipv6_link_local(v6) => 2,
            IpAddr::V4(_) => 3,
            IpAddr::V6(v6) if !v6.is_loopback() => 4,
            IpAddr::V6(_) => 5,
        };
        let better = best.is_none_or(|(best_rank, best_ip)| {
            rank < best_rank || (rank == best_rank && ip < best_ip)
        });
        if better {
            best = Some((rank, ip));
        }
    }
    best.map(|(_, ip)| ip)
}

/// `Ipv6Addr::is_unicast_link_local` is unstable on the pinned Rust version.
const fn is_ipv6_link_local(addr: std::net::Ipv6Addr) -> bool {
    (addr.segments()[0] & 0xffc0) == 0xfe80
}

/// Parse a full 32-byte public key from 64 hex characters.
fn parse_public_key(value: &str) -> Option<[u8; 32]> {
    let mut key = [0u8; 32];
    hex::decode_to_slice(value.trim(), &mut key).ok()?;
    Some(key)
}

/// A running mDNS browser with a snapshot of the tablets it has seen.
///
/// The browser lives on its own thread so the daemon's single-threaded IPC loop
/// never blocks on multicast traffic. Dropping the value shuts the daemon down
/// and joins the thread.
pub struct Discovery {
    tablets: Arc<Mutex<BTreeMap<String, TabletAdvert>>>,
    daemon: ServiceDaemon,
    thread: Option<JoinHandle<()>>,
}

impl Discovery {
    /// Start browsing for `_libretab._tcp.local.` on every interface.
    ///
    /// # Errors
    /// Returns [`WifiError`] if the mDNS daemon cannot start. Callers should
    /// treat this as "Wi-Fi discovery is unavailable" rather than fatal.
    pub fn start() -> Result<Self, WifiError> {
        let daemon = ServiceDaemon::new()?;
        let receiver = daemon.browse(SERVICE_TYPE)?;
        let tablets = Arc::new(Mutex::new(BTreeMap::new()));
        let shared = Arc::clone(&tablets);

        let thread = thread::Builder::new()
            .name("libretab-mdns".to_owned())
            .spawn(move || {
                while let Ok(event) = receiver.recv() {
                    let mut guard = lock(&shared);
                    match event {
                        ServiceEvent::ServiceResolved(resolved) => {
                            if let Some(advert) = TabletAdvert::from_resolved(&resolved) {
                                tracing::debug!(
                                    address = %advert.id(),
                                    name = %advert.device_name,
                                    "Wi-Fi tablet discovered"
                                );
                                guard.insert(advert.fullname.clone(), advert);
                            }
                        }
                        ServiceEvent::ServiceRemoved(_, fullname) => {
                            guard.remove(&fullname);
                        }
                        // SearchStarted/Found/Stopped carry nothing the list needs.
                        _ => {}
                    }
                }
            })?;

        Ok(Self {
            tablets,
            daemon,
            thread: Some(thread),
        })
    }

    /// Current list, ordered by full name so repeated calls are stable.
    #[must_use]
    pub fn tablets(&self) -> Vec<TabletAdvert> {
        lock(&self.tablets).values().cloned().collect()
    }

    /// Find the tablet a client selected by `address:port`.
    #[must_use]
    pub fn find(&self, address: &str) -> Option<TabletAdvert> {
        let wanted: SocketAddr = address.trim().parse().ok()?;
        lock(&self.tablets)
            .values()
            .find(|advert| advert.address == wanted)
            .cloned()
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        // Stops the daemon and closes the browse channel, which ends the
        // thread's `recv` loop. Then join so the thread (and its sockets) are
        // gone before the process exits or a test starts the next daemon.
        let _ = self.daemon.stop_browse(SERVICE_TYPE);
        let _ = self.daemon.shutdown();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl std::fmt::Debug for Discovery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Discovery")
            .field("tablets", &self.tablets.lock().map(|g| g.len()).ok())
            .finish_non_exhaustive()
    }
}

fn lock(
    map: &Mutex<BTreeMap<String, TabletAdvert>>,
) -> MutexGuard<'_, BTreeMap<String, TabletAdvert>> {
    map.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Dial a discovered (or manually typed) `host:port` with a bounded timeout.
///
/// # Errors
/// Returns the last connection error, or [`io::ErrorKind::InvalidInput`] when
/// the string has no port or resolves to nothing.
pub fn connect(address: &str, timeout: Duration) -> io::Result<TcpStream> {
    let address = address.trim();
    let resolved: Vec<SocketAddr> = address.to_socket_addrs()?.collect();
    if resolved.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{address:?} did not resolve to an address"),
        ));
    }

    let mut last_error = None;
    for candidate in resolved {
        match TcpStream::connect_timeout(&candidate, timeout) {
            Ok(stream) => {
                // Interactive input and video latency both benefit; ADB does
                // the same on its session socket.
                stream.set_nodelay(true)?;
                return Ok(stream);
            }
            Err(err) => last_error = Some(err),
        }
    }
    Err(last_error
        .unwrap_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no address to connect to")))
}

/// Advertise a tablet endpoint. Used by tests and the simulated tablet; the
/// real app registers through Android's `NsdManager` instead.
///
/// # Errors
/// Returns [`WifiError`] if the daemon or the record cannot be created.
pub fn advertise(
    instance: &str,
    port: u16,
    public_key: Option<&[u8; 32]>,
    device_name: &str,
) -> Result<(ServiceDaemon, ServiceInfo), WifiError> {
    let fingerprint = public_key.map(hex::encode);
    let mut properties = vec![
        (TXT_VERSION.to_owned(), "0.1".to_owned()),
        (TXT_NAME.to_owned(), device_name.to_owned()),
    ];
    if let Some(fingerprint) = fingerprint {
        properties.push((TXT_FINGERPRINT.to_owned(), fingerprint));
    }
    let info = ServiceInfo::new(
        SERVICE_TYPE,
        instance,
        &format!("{instance}.local."),
        // No literal address: `enable_addr_auto` fills in the host's own
        // addresses and follows changes (new Wi-Fi network, DHCP renewal).
        "",
        port,
        &properties[..],
    )?
    .enable_addr_auto();
    let daemon = ServiceDaemon::new()?;
    daemon.register(info.clone())?;
    Ok((daemon, info))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn service(properties: &[(&str, &str)]) -> ResolvedService {
        let properties: Vec<(String, String)> = properties
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        ServiceInfo::new(
            SERVICE_TYPE,
            "Galaxy Tab",
            "tab.local.",
            "192.168.1.5",
            45_123,
            &properties[..],
        )
        .expect("valid service info")
        .as_resolved_service()
    }

    #[test]
    fn resolves_name_and_key() {
        let key = [0xabu8; 32];
        let resolved = service(&[
            (TXT_NAME, "Galaxy Tab S6 Lite"),
            (TXT_VERSION, "0.1"),
            (TXT_FINGERPRINT, &hex::encode(key)),
        ]);
        let advert = TabletAdvert::from_resolved(&resolved).expect("resolved");

        assert_eq!(advert.address, "192.168.1.5:45123".parse().unwrap());
        assert_eq!(advert.device_name, "Galaxy Tab S6 Lite");
        assert_eq!(advert.version.as_deref(), Some("0.1"));
        assert_eq!(advert.public_key, Some(key));
        assert_eq!(advert.id(), "192.168.1.5:45123");
        // Same display form as a stored peer's fingerprint.
        assert_eq!(advert.fingerprint(), "abababab");
    }

    #[test]
    fn a_missing_or_invalid_key_is_not_fatal() {
        let advert = TabletAdvert::from_resolved(&service(&[])).expect("resolved");
        assert_eq!(advert.public_key, None);
        assert_eq!(advert.device_name, "Galaxy Tab");
        assert_eq!(advert.fingerprint(), "-");

        let advert = TabletAdvert::from_resolved(&service(&[(TXT_FINGERPRINT, "not-hex")]))
            .expect("resolved");
        assert_eq!(advert.public_key, None);
    }

    #[test]
    fn prefers_routable_ipv4_over_ipv6() {
        let info = ServiceInfo::new(
            SERVICE_TYPE,
            "Tab",
            "tab.local.",
            "fe80::1,192.168.1.7",
            5000,
            &[(TXT_NAME, "Tab")][..],
        )
        .expect("valid service info");
        let advert = TabletAdvert::from_resolved(&info.as_resolved_service()).expect("resolved");
        assert_eq!(
            advert.address.ip(),
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 7))
        );
    }

    #[test]
    fn several_usable_addresses_pick_a_stable_one() {
        let info = ServiceInfo::new(
            SERVICE_TYPE,
            "Tab",
            "tab.local.",
            "10.0.0.9,192.168.1.30",
            5000,
            &[(TXT_NAME, "Tab")][..],
        )
        .expect("valid service info");
        let advert = TabletAdvert::from_resolved(&info.as_resolved_service()).expect("resolved");
        assert_eq!(
            advert.address.ip(),
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 9)),
            "equal ranks must resolve deterministically"
        );
    }

    #[test]
    fn rejects_a_record_without_an_address() {
        let mut resolved = service(&[]);
        resolved.addresses.clear();
        assert!(TabletAdvert::from_resolved(&resolved).is_none());
    }

    /// Real multicast round trip; ignored because CI sandboxes and networks
    /// with client isolation block mDNS. Run with
    /// `cargo test -p libretab-core --lib wifi -- --ignored` on the dev machine.
    #[test]
    #[ignore = "needs multicast DNS on the local machine/network"]
    fn discovers_an_advertised_tablet() {
        let key = [0x5au8; 32];
        let listener = std::net::TcpListener::bind(("0.0.0.0", 0)).expect("bind port");
        let port = listener.local_addr().expect("port").port();
        let (_advertiser, _info) =
            advertise("LibreTab discovery test", port, Some(&key), "Test Tab").expect("advertise");
        let discovery = Discovery::start().expect("browse");

        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            if let Some(advert) = discovery
                .tablets()
                .into_iter()
                .find(|advert| advert.public_key == Some(key))
            {
                assert_eq!(advert.device_name, "Test Tab");
                assert_eq!(advert.address.port(), port);
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("tablet was not discovered: {:?}", discovery.tablets());
    }
}
