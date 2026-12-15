//! Read the source address selected by the OS, not a gateway or a bound listener.
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, UdpSocket};

fn usable(ip: IpAddr) -> bool {
    !ip.is_unspecified()
        && !ip.is_loopback()
        && !ip.is_multicast()
        && match ip {
            IpAddr::V4(v) => !v.is_link_local() && !v.is_broadcast(),
            IpAddr::V6(v) => !v.is_unicast_link_local(),
        }
}

pub(super) fn local_host() -> Option<IpAddr> {
    // Numeric documentation destinations only. UDP connect selects a route
    // without DNS, a handshake, or any send; both sockets are transient.
    [
        (Ipv4Addr::UNSPECIFIED.into(), IpAddr::from([192, 0, 2, 1])),
        (
            Ipv6Addr::UNSPECIFIED.into(),
            IpAddr::from([0x2001, 0xdb8, 0, 0, 0, 0, 0, 1]),
        ),
    ]
    .into_iter()
    .find_map(|(source, destination): (IpAddr, IpAddr)| {
        let socket = UdpSocket::bind((source, 0)).ok()?;
        socket.connect((destination, 9)).ok()?;
        Some(socket.local_addr().ok()?.ip()).filter(|&ip| usable(ip))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tcp_default_excludes_non_routable_source_addresses() {
        for value in [
            "127.0.0.1",
            "::1",
            "0.0.0.0",
            "::",
            "169.254.1.2",
            "fe80::1",
            "224.0.0.1",
        ] {
            assert!(!usable(value.parse().unwrap()));
        }
        for value in ["192.168.1.2", "10.0.1.2", "2001:db8::5"] {
            assert!(usable(value.parse().unwrap()));
        }
    }
}
