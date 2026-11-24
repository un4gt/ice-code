use std::{
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
};

use t3coder_core::runtime::{DEFAULT_PORT, RuntimeBinding, RuntimeMode};

#[test]
fn only_an_implicit_web_port_has_a_fallback() {
    for (mode, requested, preferred, fallback) in [
        (RuntimeMode::Web, None, DEFAULT_PORT, Some(0)),
        (RuntimeMode::Desktop, None, DEFAULT_PORT, None),
        (RuntimeMode::Web, Some(0), 0, None),
        (RuntimeMode::Web, Some(4800), 4800, None),
    ] {
        let binding = RuntimeBinding::resolve(mode, None, requested).unwrap();
        assert_eq!(
            binding.address(),
            SocketAddr::from((Ipv4Addr::LOCALHOST, preferred))
        );
        assert_eq!(
            binding.fallback_address(),
            fallback.map(|port| SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
        );
    }
}

#[test]
fn binding_preserves_ipv6_loopback_and_rejects_external_addresses() {
    let binding =
        RuntimeBinding::resolve(RuntimeMode::Web, Some(Ipv6Addr::LOCALHOST.into()), None).unwrap();
    assert_eq!(
        binding.address(),
        SocketAddr::from((Ipv6Addr::LOCALHOST, DEFAULT_PORT))
    );
    assert_eq!(
        binding.fallback_address(),
        Some(SocketAddr::from((Ipv6Addr::LOCALHOST, 0)))
    );

    let error = RuntimeBinding::resolve(RuntimeMode::Web, Some(Ipv4Addr::UNSPECIFIED.into()), None)
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
}
