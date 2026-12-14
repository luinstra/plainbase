//! The address `serve` binds for the configured host and port. Unlike the `net` predicates, it
//! resolves names.

use std::io;
use std::net::{Ipv6Addr, SocketAddr, ToSocketAddrs};

use crate::PlainbaseConfig;

/// The one address `serve` binds. Brackets come off an IPv6 literal only.
pub fn resolve_bind_address(config: &PlainbaseConfig) -> io::Result<SocketAddr> {
    let port = u16::try_from(config.port).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("port out of range: {}", config.port),
        )
    })?;
    let host = config.host.as_str();
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .filter(|host| {
            let address = host.split_once('%').map_or(*host, |(address, _)| address);
            address.parse::<Ipv6Addr>().is_ok()
        })
        .unwrap_or(host);
    // Prefer IPv4, as Plainbase 0.7 did, keeping resolver order within each family.
    (host, port)
        .to_socket_addrs()?
        .min_by_key(SocketAddr::is_ipv6)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                format!("no address for {}", config.host),
            )
        })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use indexmap::IndexMap;

    use super::*;
    use crate::ConfigLoader;

    fn assert_bind_address(host: &str, expected: &str) {
        let env = IndexMap::from([
            (
                "DATA_DIR".to_owned(),
                "/plainbase-config-test-unused".to_owned(),
            ),
            ("PLAINBASE_HOST".to_owned(), host.to_owned()),
            ("PLAINBASE_PORT".to_owned(), "8675".to_owned()),
        ]);
        let config = ConfigLoader::from_env(&env, Path::new("/")).unwrap();
        let address = resolve_bind_address(&config)
            .unwrap_or_else(|error| panic!("resolving {host}: {error}"));
        assert_eq!(address, expected.parse::<SocketAddr>().unwrap(), "{host}");
    }

    #[test]
    fn loopback_literals_resolve_to_the_configured_address() {
        assert_bind_address("[::1]", "[::1]:8675");
        assert_bind_address("::1", "[::1]:8675");
        assert_bind_address("127.0.0.1", "127.0.0.1:8675");
    }

    #[test]
    fn localhost_prefers_ipv4() {
        assert_bind_address("localhost", "127.0.0.1:8675");
    }
}
