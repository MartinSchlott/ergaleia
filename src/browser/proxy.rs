//! The only way out for Chrome's connections.
//!
//! Checking addresses in the page is not enough: a public name can point to this machine, and a
//! page can open connections in many ways. So Chrome sends every connection through this small
//! SOCKS5 server, which resolves the name itself and connects to the address it has checked.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::net::{SocketAddrV4, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Which connections a page may open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Network {
    None,
    /// The internet, but nothing on this machine or in its local network.
    Public,
    Everything,
}

pub(super) struct Proxy {
    pub address: SocketAddr,
    shared: Arc<Shared>,
}

struct Shared {
    network: Network,
    stopped: AtomicBool,
    refused: Mutex<Vec<String>>,
}

impl Proxy {
    pub fn start(network: Network) -> io::Result<Self> {
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))?;
        let address = listener.local_addr()?;
        let shared = Arc::new(Shared {
            network,
            stopped: AtomicBool::new(false),
            refused: Mutex::default(),
        });
        let server = shared.clone();
        std::thread::spawn(move || {
            for client in listener.incoming() {
                if server.stopped.load(Ordering::Relaxed) {
                    return;
                }
                if let Ok(client) = client {
                    let server = server.clone();
                    std::thread::spawn(move || {
                        let _ = serve(client, &server);
                    });
                }
            }
        });
        Ok(Proxy { address, shared })
    }

    /// Hosts that were refused because they are local, or because there is no network at all.
    pub fn refused(&self) -> Vec<String> {
        let refused = self.shared.refused.lock();
        refused.unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Relaxed);
        // Wakes the thread that waits for the next connection.
        let _ = TcpStream::connect(self.address);
    }
}

/// RFC 1928, reduced to what Chrome uses: no authentication, only CONNECT.
fn serve(mut client: TcpStream, shared: &Shared) -> io::Result<()> {
    client.set_read_timeout(Some(Duration::from_secs(30)))?;
    let [_, methods] = read(&mut client)?;
    io::copy(&mut (&client).take(u64::from(methods)), &mut io::sink())?;
    client.write_all(&[5, 0])?;

    let [_, command, _, kind] = read(&mut client)?;
    let host = match kind {
        1 => Ipv4Addr::from(read::<4>(&mut client)?).to_string(),
        4 => Ipv6Addr::from(read::<16>(&mut client)?).to_string(),
        3 => {
            let [length] = read(&mut client)?;
            let mut name = vec![0; length.into()];
            client.read_exact(&mut name)?;
            String::from_utf8(name).map_err(io::Error::other)?
        }
        _ => return Ok(()),
    };
    let port = u16::from_be_bytes(read(&mut client)?);
    let mut answer = |code: u8| client.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]);
    if command != 1 {
        return answer(7);
    }

    let addresses: Vec<SocketAddr> = match shared.network {
        Network::None => vec![],
        _ => match (host.as_str(), port).to_socket_addrs() {
            Ok(found) => found.collect(),
            Err(_) => return answer(4),
        },
    };
    let allowed: Vec<SocketAddr> = addresses
        .into_iter()
        .filter(|a| shared.network == Network::Everything || is_public(a.ip()))
        .collect();
    if allowed.is_empty() {
        let mut refused = shared.refused.lock().unwrap_or_else(|e| e.into_inner());
        let name = format!("{host}:{port}");
        if refused.len() < 20 && !refused.contains(&name) {
            refused.push(name);
        }
        return answer(2);
    }
    let Some(server) = allowed
        .iter()
        .find_map(|a| TcpStream::connect_timeout(a, Duration::from_secs(10)).ok())
    else {
        return answer(5);
    };
    answer(0)?;
    client.set_read_timeout(None)?;

    let (mut from_client, mut to_server) = (client.try_clone()?, server.try_clone()?);
    std::thread::spawn(move || {
        let _ = io::copy(&mut from_client, &mut to_server);
        let _ = to_server.shutdown(Shutdown::Write);
    });
    let mut server = server;
    let _ = io::copy(&mut server, &mut client);
    let _ = server.shutdown(Shutdown::Both);
    client.shutdown(Shutdown::Both)
}

fn read<const N: usize>(from: &mut TcpStream) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    from.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Not private, not this machine, not reserved.
fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_documentation()
                || a == 0
                || a >= 224
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && (18..20).contains(&b)))
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            let inner = |high: u16, low: u16| {
                let [a, b] = high.to_be_bytes();
                let [c, d] = low.to_be_bytes();
                is_public(Ipv4Addr::new(a, b, c, d).into())
            };
            // Addresses that carry an IPv4 address lead where that one leads.
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public(v4.into());
            }
            match s[0] {
                0x64 if s[1] == 0xff9b => inner(s[6], s[7]),
                0x2002 => inner(s[1], s[2]),
                0x2001 if s[1] == 0xdb8 => false,
                // The range from which global addresses are assigned.
                first => (0x2000..0x4000).contains(&first),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_addresses_are_recognised() {
        for local in [
            "127.0.0.1",
            "10.1.2.3",
            "172.20.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "0.0.0.0",
            "100.100.1.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "fd00::1",
            "::ffff:127.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::",
            "ff02::1",
        ] {
            assert!(!is_public(local.parse().unwrap()), "{local}");
        }
        for public in ["1.1.1.1", "172.32.0.1", "2606:4700::1111", "::ffff:1.1.1.1"] {
            assert!(is_public(public.parse().unwrap()), "{public}");
        }
    }

    /// Returns the answer code for a request to `host`.
    fn ask(proxy: &Proxy, host: &str, port: u16) -> (u8, TcpStream) {
        let mut stream = TcpStream::connect(proxy.address).unwrap();
        stream.write_all(&[5, 1, 0]).unwrap();
        assert_eq!(read(&mut stream).unwrap(), [5, 0]);
        let mut request = vec![5, 1, 0, 3, host.len() as u8];
        request.extend(host.as_bytes());
        request.extend(port.to_be_bytes());
        stream.write_all(&request).unwrap();
        let [_, code, ..] = read::<10>(&mut stream).unwrap();
        (code, stream)
    }

    #[test]
    fn a_name_that_leads_here_is_refused() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in server.incoming() {
                stream.unwrap().write_all(b"hello").unwrap();
            }
        });
        for network in [Network::None, Network::Public] {
            let proxy = Proxy::start(network).unwrap();
            assert_eq!(ask(&proxy, "localhost", port).0, 2);
            assert_eq!(proxy.refused(), [format!("localhost:{port}")]);
        }
        let proxy = Proxy::start(Network::Everything).unwrap();
        let (code, mut stream) = ask(&proxy, "localhost", port);
        let mut text = String::new();
        stream.read_to_string(&mut text).unwrap();
        assert_eq!((code, text.as_str()), (0, "hello"));
    }
}
