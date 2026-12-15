//! A SOCKS5 CONNECT proxy. Resolve once and connect to those exact addresses,
//! including for redirects, preloads and other requests outside CDP Fetch.
use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, lookup_host},
    task::{JoinHandle, JoinSet},
    time::timeout,
};

fn public(ip: IpAddr, local: &[IpAddr]) -> bool {
    if local.contains(&ip) {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_documentation()
                || a == 0
                || a >= 224
                || a == 100 && (64..128).contains(&b)
                || a == 198 && matches!(b, 18 | 19)
                || [a, b, c] == [192, 0, 0])
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            let embedded = |start: usize| {
                public(
                    Ipv4Addr::from(((s[start] as u32) << 16) | u32::from(s[start + 1])).into(),
                    local,
                )
            };
            match s {
                [0x64, 0xff9b, 0, 0, 0, 0, ..] => embedded(6),
                [0x2002, ..] => embedded(1),
                [0x2001, 0 | 0xdb8, ..] => false,
                _ => s[0] & 0xe000 == 0x2000,
            }
        }
    }
}

async fn connect(client: &mut TcpStream) -> io::Result<TcpStream> {
    let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
    let mut header = [0; 4];
    client.read_exact(&mut header[..2]).await?;
    let mut methods = vec![0; usize::from(header[1])];
    client.read_exact(&mut methods).await?;
    if header[0] != 5 || !methods.contains(&0) {
        return Err(denied());
    }
    client.write_all(&[5, 0]).await?;
    client.read_exact(&mut header).await?;
    if header[..3] != [5, 1, 0] {
        return Err(denied());
    }
    let host = match header[3] {
        1 => Ipv4Addr::from(client.read_u32().await?).to_string(),
        3 => {
            let mut name = vec![0; client.read_u8().await? as usize];
            client.read_exact(&mut name).await?;
            let host = String::from_utf8(name).map_err(|_| denied())?;
            if !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            {
                return Err(denied());
            }
            host
        }
        4 => std::net::Ipv6Addr::from(client.read_u128().await?).to_string(),
        _ => return Err(denied()),
    };
    let port = client.read_u16().await?;
    let addresses: Vec<_> = lookup_host((host.as_str(), port)).await?.collect();
    let local: Vec<_> = if_addrs::get_if_addrs()?
        .iter()
        .map(|iface| iface.ip())
        .collect();
    if port == 0 || addresses.iter().any(|addr| !public(addr.ip(), &local)) {
        return Err(denied());
    }
    TcpStream::connect(addresses.as_slice()).await
}

pub(super) async fn start() -> io::Result<(SocketAddr, JoinHandle<()>)> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let address = listener.local_addr()?;
    let task = tokio::spawn(async move {
        let mut tunnels = JoinSet::new();
        loop {
            tokio::select! {
                Ok((mut client, _)) = listener.accept(), if tunnels.len() < 128 => {
                    tunnels.spawn(async move {
                        let target = timeout(Duration::from_secs(10), connect(&mut client)).await;
                        let Ok(Ok(mut upstream)) = target else {
                            let _ = client.write_all(&[5, 2, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                            return;
                        };
                        if client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.is_ok() {
                            let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                        }
                    });
                }
                _ = tunnels.join_next(), if !tunnels.is_empty() => {}
                else => break,
            }
        }
    });
    Ok((address, task))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_local_and_translated_addresses() -> io::Result<()> {
        let own = [IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8))];
        for ip in [
            "127.0.0.1",
            "192.168.1.2",
            "169.254.169.254",
            "100.64.1.1",
            "10.0.0.1",
            "198.18.0.1",
            "8.8.8.8",
            "::1",
            "::ffff:127.0.0.1",
            "64:ff9b::a00:1",
            "2002:7f00:1::",
            "fc00::1",
            "fe80::1",
        ] {
            assert!(!public(ip.parse().map_err(io::Error::other)?, &own), "{ip}");
        }
        assert!(public("1.1.1.1".parse().map_err(io::Error::other)?, &own));
        Ok(())
    }
}
