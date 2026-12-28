//! The address this PC has at home: the one of its own Wi-Fi or cable, not of
//! a VPN or a virtual machine, which a phone can't reach.

use std::net::Ipv4Addr;

use windows::Win32::NetworkManagement::IpHelper::{GAA_FLAG_INCLUDE_GATEWAYS, GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

const CABLE: u32 = 6;
const WIFI: u32 = 71;
/// What stands in the names of adapters no phone is on.
const NOT_HOME: [&str; 11] = ["virtual", "vpn", "tunnel", "tap-", "hyper-v", "tailscale", "zerotier", "wintun", "wireguard", "pangp", "loopback"];

#[derive(Clone, Debug, PartialEq)]
struct Adapter {
    name: String,
    kind: u32,
    /// It leads to a router.
    leads: bool,
    metric: u32,
    at: Ipv4Addr,
}

fn best(all: &[Adapter]) -> Option<Ipv4Addr> {
    let home = |a: &&Adapter| matches!(a.kind, CABLE | WIFI) && a.leads && a.at.is_private() && !NOT_HOME.iter().any(|n| a.name.to_lowercase().contains(n));
    all.iter().filter(home).min_by_key(|a| a.metric).map(|a| a.at)
}

pub fn address() -> Option<Ipv4Addr> {
    best(&adapters())
}

fn adapters() -> Vec<Adapter> {
    let mut out = Vec::new();
    let mut size = 32 * 1024u32;
    unsafe {
        // Once more when it grew meanwhile.
        for _ in 0..3 {
            let mut buf = vec![0u64; (size as usize).div_ceil(8)];
            let first = buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
            if GetAdaptersAddresses(u32::from(AF_INET.0), GAA_FLAG_INCLUDE_GATEWAYS, None, Some(first), &mut size) != 0 {
                continue;
            }
            let mut next = first;
            while let Some(a) = next.as_ref() {
                next = a.Next;
                if a.OperStatus != IfOperStatusUp {
                    continue;
                }
                let name = a.Description.to_string().unwrap_or_default();
                let mut unicast = a.FirstUnicastAddress;
                while let Some(u) = unicast.as_ref() {
                    unicast = u.Next;
                    if let Some(s) = u.Address.lpSockaddr.as_ref().filter(|s| s.sa_family == AF_INET) {
                        let at = (*(s as *const _ as *const SOCKADDR_IN)).sin_addr.S_un.S_addr;
                        out.push(Adapter { name: name.clone(), kind: a.IfType, leads: !a.FirstGatewayAddress.is_null(), metric: a.Ipv4Metric, at: Ipv4Addr::from(at.to_ne_bytes()) });
                    }
                }
            }
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vpn_or_a_virtual_machine_is_not_home() {
        let a = |name: &str, kind, leads, metric, at: [u8; 4]| Adapter { name: name.into(), kind, leads, metric, at: at.into() };
        let all = [
            a("Tailscale Tunnel", 53, false, 5, [100, 90, 1, 2]),
            a("ZeroTier Virtual Port", CABLE, true, 5, [10, 147, 20, 5]),
            a("Hyper-V Virtual Ethernet Adapter", CABLE, false, 15, [172, 20, 0, 1]),
            a("Intel(R) Wi-Fi 6 AX201", WIFI, true, 45, [192, 168, 1, 30]),
            a("Intel(R) Ethernet Connection", CABLE, true, 25, [192, 168, 1, 20]),
        ];
        assert_eq!(best(&all), Some([192, 168, 1, 20].into()));
        assert_eq!(best(&all[3..4]), Some([192, 168, 1, 30].into()));
        assert_eq!(best(&all[..3]), None);
        assert_eq!(best(&[a("Ethernet", CABLE, true, 1, [8, 8, 8, 8])]), None, "right on the internet: never opened there");
    }

    /// cargo test live_address -- --ignored --nocapture
    #[test]
    #[ignore = "reads this PC's network"]
    fn live_address() {
        println!("found one: {}, of {} addresses", address().is_some(), adapters().len());
    }
}
