// SPDX-License-Identifier: MIT OR Apache-2.0

// Copyright (c) 2026-present ConicMC Project Developers
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::OnceLock;

/// The EasyTier mesh subnet (10.144.144.0/24) that must never be mistaken for
/// a physical LAN interface when binding sockets.
fn on_mesh(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    a == 10 && b == 144 && c == 144
}

/// All usable local addresses: enumerated interfaces minus loopback, the
/// unspecified address and the virtual mesh subnet, followed by the wildcard
/// addresses so sockets can bind to every interface.
pub fn local_addresses() -> &'static Vec<IpAddr> {
    static CACHE: OnceLock<Vec<IpAddr>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let mut found: Vec<IpAddr> = Vec::new();

        if let Ok(interfaces) = local_ip_address::list_afinet_netifas() {
            for (_, address) in interfaces {
                let usable = match address {
                    IpAddr::V4(ip) => {
                        !on_mesh(ip) && ip != Ipv4Addr::LOCALHOST && ip != Ipv4Addr::UNSPECIFIED
                    }
                    IpAddr::V6(ip) => {
                        ip != Ipv6Addr::LOCALHOST && ip != Ipv6Addr::UNSPECIFIED
                    }
                };
                if usable {
                    found.push(address);
                }
            }
        }

        found.push(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        found.push(IpAddr::V6(Ipv6Addr::UNSPECIFIED));
        found.sort_by(|left, right| right.cmp(left));
        found
    })
}
