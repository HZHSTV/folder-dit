//! Explicit, revocable collaboration on one private IPv4 interface. The local
//! owner API stays on loopback; guests receive a separate, restricted token.
use super::{NativeAction, bridge::Bridge, http};
use serde_json::{Value, json};
use std::net::{Ipv4Addr, TcpListener};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

const ADDRESS_REFRESH_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct LocalAddresses {
    refreshed_at: Option<Instant>,
    addresses: Vec<String>,
}

impl LocalAddresses {
    fn get(&mut self, now: Instant, discover: impl FnOnce() -> Vec<String>) -> Vec<String> {
        if self
            .refreshed_at
            .is_none_or(|last| now.saturating_duration_since(last) >= ADDRESS_REFRESH_INTERVAL)
        {
            self.addresses = discover();
            self.refreshed_at = Some(now);
        }
        self.addresses.clone()
    }
}

pub(super) struct Sharing {
    pub(super) origin: String,
    token: String,
    pub(super) active: Arc<AtomicBool>,
    listener: Option<std::thread::JoinHandle<()>>,
}

// Binding prepares a socket, but no worker serves it until the bridge has
// atomically validated and published its project scope.
pub(super) struct PreparedSharing {
    server: TcpListener,
    origin: String,
    token: String,
}

#[derive(Clone)]
pub(super) struct GuestAccess {
    pub(super) origin: String,
    pub(super) token: String,
    pub(super) active: Arc<AtomicBool>,
}

impl PreparedSharing {
    pub(super) fn bind(address: &str) -> Result<Self, String> {
        let address: Ipv4Addr = address
            .parse()
            .map_err(|_| "请选择本机的局域网 IPv4 地址")?;
        if !private_interface(address) {
            return Err("仅允许绑定私有局域网 IPv4 地址，不能使用公网、通配或回环地址".into());
        }
        // Binding to the chosen address also verifies that it belongs to this
        // computer. Never bind 0.0.0.0, create router mappings, or discover WAN IPs.
        let server = TcpListener::bind((address, 0))
            .map_err(|error| format!("无法监听所选局域网地址：{error}"))?;
        server
            .set_nonblocking(true)
            .map_err(|error| error.to_string())?;
        let origin = format!(
            "http://{}",
            server.local_addr().map_err(|error| error.to_string())?
        );
        let token = super::session_token()?;
        Ok(Self {
            server,
            origin,
            token,
        })
    }

    pub(super) fn start(
        self,
        bridge: Arc<Bridge>,
        actions: mpsc::SyncSender<NativeAction>,
    ) -> Result<Sharing, String> {
        let Self {
            server,
            origin,
            token,
        } = self;
        let active = Arc::new(AtomicBool::new(true));
        let access = GuestAccess {
            origin: origin.clone(),
            token: token.clone(),
            active: Arc::clone(&active),
        };
        let listener = std::thread::Builder::new()
            .spawn(move || http::serve_guest(server, bridge, actions, access))
            .map_err(|error| error.to_string())?;
        Ok(Sharing {
            origin,
            token,
            active,
            listener: Some(listener),
        })
    }
}

impl Sharing {
    pub(super) fn invite_url(&self) -> String {
        format!("{}/#token={}", self.origin, self.token)
    }
}

impl Drop for Sharing {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
    }
}

pub(super) fn private_interface(address: Ipv4Addr) -> bool {
    address.is_private() || address.is_link_local()
}

pub(super) fn permitted_peer(address: std::net::IpAddr) -> bool {
    matches!(address, std::net::IpAddr::V4(address) if private_interface(address) || address.is_loopback())
}

pub(super) fn addresses(bridge: &Bridge, guest: bool) -> Vec<String> {
    // Routine polling must not enumerate interfaces at preview frame rate.
    // Cache even an empty result, but refresh soon after network changes. These
    // are suggestions only: PreparedSharing::bind still validates and binds the chosen
    // private address afresh, regardless of the cached list.
    if guest {
        Vec::new()
    } else {
        bridge
            .local_addresses
            .lock()
            .unwrap()
            .get(Instant::now(), local_addresses)
    }
}

// The caller holds events so revocation cannot change the sharing state between
// this capture and the stateRevision attached to it.
pub(super) fn session(bridge: &Bridge, guest: bool, addresses: Vec<String>) -> Value {
    let sharing = bridge.sharing.lock().unwrap();
    let active = sharing
        .as_ref()
        .filter(|sharing| sharing.active.load(Ordering::Acquire));
    json!({
        "role": if guest { "guest" } else { "host" },
        "sharing": active.is_some(),
        "addresses": addresses,
        "inviteUrl": if guest { None } else { active.map(Sharing::invite_url) },
        "commandRevision": bridge.command_revision.load(Ordering::Acquire),
    })
}

pub(super) fn local_addresses() -> Vec<String> {
    let mut addresses = Vec::new();
    #[cfg(unix)]
    unsafe {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut list) == 0 {
            let mut entry = list;
            while !entry.is_null() {
                let interface = &*entry;
                if !interface.ifa_addr.is_null()
                    && (*interface.ifa_addr).sa_family as i32 == libc::AF_INET
                    && interface.ifa_flags & libc::IFF_UP as u32 != 0
                {
                    let socket = &*(interface.ifa_addr as *const libc::sockaddr_in);
                    let address = Ipv4Addr::from(socket.sin_addr.s_addr.to_ne_bytes());
                    if private_interface(address) {
                        addresses.push(address.to_string());
                    }
                }
                entry = interface.ifa_next;
            }
            libc::freeifaddrs(list);
        }
    }
    // On Windows std's UDP route lookup provides the default interface without
    // transmitting a packet. The owner can enter another private local address.
    if addresses.is_empty()
        && let Ok(socket) = std::net::UdpSocket::bind("0.0.0.0:0")
        && socket.connect("192.168.255.254:9").is_ok()
        && let Ok(std::net::SocketAddr::V4(address)) = socket.local_addr()
        && private_interface(*address.ip())
    {
        addresses.push(address.ip().to_string());
    }
    addresses.sort();
    addresses.dedup();
    addresses
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_polls_reuse_addresses_until_the_refresh_interval() {
        let mut cache = LocalAddresses::default();
        let now = Instant::now();
        let mut calls = 0;
        for poll in 0..125 {
            let addresses = cache.get(now + Duration::from_millis(poll * 40), || {
                calls += 1;
                vec!["192.168.1.2".into()]
            });
            assert_eq!(addresses, ["192.168.1.2"]);
        }
        assert_eq!(calls, 1, "40 ms polls must share one interface lookup");
        let addresses = cache.get(now + ADDRESS_REFRESH_INTERVAL, || {
            calls += 1;
            vec!["10.0.0.3".into()]
        });
        assert_eq!(calls, 2);
        assert_eq!(addresses, ["10.0.0.3"], "network changes become visible");
        assert_eq!(
            cache.get(now + ADDRESS_REFRESH_INTERVAL, || panic!("cache hit")),
            ["10.0.0.3"]
        );
    }

    #[test]
    fn empty_addresses_are_cached_and_removed_interfaces_expire() {
        let mut cache = LocalAddresses::default();
        let now = Instant::now();
        assert!(cache.get(now, Vec::new).is_empty());
        assert!(
            cache
                .get(now + Duration::from_secs(1), || panic!("empty cache hit"))
                .is_empty()
        );
        assert_eq!(
            cache.get(now + ADDRESS_REFRESH_INTERVAL, || vec!["10.0.0.4".into()]),
            ["10.0.0.4"]
        );
        assert!(
            cache
                .get(now + ADDRESS_REFRESH_INTERVAL * 2, Vec::new)
                .is_empty()
        );
    }

    #[test]
    fn only_private_interfaces_and_private_peers_are_allowed() {
        for value in ["10.1.2.3", "172.16.0.1", "192.168.1.10", "169.254.10.2"] {
            let address = value.parse().unwrap();
            assert!(private_interface(address));
            assert!(permitted_peer(std::net::IpAddr::V4(address)));
        }
        for value in [
            "0.0.0.0",
            "127.0.0.1",
            "8.8.8.8",
            "172.32.0.1",
            "224.0.0.1",
            "255.255.255.255",
        ] {
            assert!(!private_interface(value.parse().unwrap()));
        }
        assert!(permitted_peer("127.0.0.1".parse().unwrap()));
        assert!(!permitted_peer("8.8.8.8".parse().unwrap()));
        assert!(!permitted_peer("::1".parse().unwrap()));
    }
}
