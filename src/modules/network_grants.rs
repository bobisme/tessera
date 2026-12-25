//! The network flags of a built program: which transport is bound, and which
//! exact targets it may use.
use super::{
    network::{ConnectTarget, LoopbackTransport, NetworkScheme, ResolveTarget},
    network_state::NetworkGrant,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::{IpAddr, SocketAddr},
};

#[derive(Default)]
pub(crate) struct NetworkGrants {
    bound: bool,
    hosts: BTreeMap<String, IpAddr>,
    connect: BTreeSet<ConnectTarget>,
    listen: BTreeSet<SocketAddr>,
    resolve: BTreeSet<ResolveTarget>,
}

impl NetworkGrants {
    pub(super) fn provider(&self) -> Option<LoopbackTransport> {
        self.bound.then(|| {
            self.hosts
                .iter()
                .fold(LoopbackTransport::default(), |transport, (host, ip)| {
                    transport.with_host(host.as_str(), *ip)
                })
        })
    }

    pub(crate) fn parse(&mut self, flag: &[u8]) -> Result<(), &'static str> {
        const USAGE: &str = "expected --network, --net-listen=ADDR, --net-connect=SCHEME,HOST,ADDR, --net-resolve=HOST,PORT, or --net-host=HOST,IP";
        let flag = std::str::from_utf8(flag).map_err(|_| USAGE)?;
        if flag == "--network" {
            self.bound = true;
            return Ok(());
        }
        let (option, value) = flag.split_once('=').ok_or(USAGE)?;
        let endpoint = |value: &str| {
            value
                .parse::<SocketAddr>()
                .ok()
                .filter(|endpoint| endpoint.ip().is_loopback() && endpoint.port() != 0)
                .ok_or(USAGE)
        };
        match option {
            "--net-listen" => {
                self.listen.insert(endpoint(value)?);
            }
            "--net-connect" => {
                let (scheme, target) = value.split_once(',').ok_or(USAGE)?;
                let (host, addr) = target.split_once(',').ok_or(USAGE)?;
                let endpoint = endpoint(addr)?;
                let grant = match scheme {
                    "tcp" if host == endpoint.ip().to_string() => ConnectTarget::tcp(endpoint),
                    "http" if !host.is_empty() => ConnectTarget {
                        scheme: NetworkScheme::Http,
                        host: host.into(),
                        endpoint,
                    },
                    _ => return Err(USAGE),
                };
                self.connect.insert(grant);
            }
            "--net-host" | "--net-resolve" => {
                let (host, arg) = value
                    .split_once(',')
                    .filter(|(host, _)| !host.is_empty())
                    .ok_or(USAGE)?;
                if option == "--net-host" {
                    let addr = arg
                        .parse::<IpAddr>()
                        .ok()
                        .filter(IpAddr::is_loopback)
                        .ok_or(USAGE)?;
                    if self.hosts.insert(host.into(), addr).is_some() {
                        return Err(USAGE);
                    }
                } else {
                    let port = arg
                        .parse::<u16>()
                        .ok()
                        .filter(|port| *port != 0)
                        .ok_or(USAGE)?;
                    self.resolve.insert(ResolveTarget {
                        host: host.into(),
                        port,
                    });
                }
            }
            _ => return Err(USAGE),
        }
        Ok(())
    }

    pub(super) fn allows(&self, grant: &NetworkGrant<'_>) -> bool {
        match *grant {
            NetworkGrant::Connect(target) => self.connect.contains(target),
            NetworkGrant::Listen(endpoint) => self.listen.contains(endpoint),
            NetworkGrant::Resolve(target) => self.resolve.contains(target),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(flags: &[&str]) -> Result<NetworkGrants, &'static str> {
        let mut grants = NetworkGrants::default();
        for flag in flags {
            grants.parse(flag.as_bytes())?;
        }
        Ok(grants)
    }

    #[test]
    fn a_flag_grants_one_exact_target() {
        let grants = parsed(&[
            "--net-listen=127.0.0.1:80",
            "--net-connect=tcp,127.0.0.1,127.0.0.1:81",
            "--net-connect=http,api.test,[::1]:82",
            "--net-resolve=api.test,82",
        ])
        .unwrap();
        assert!(grants.provider().is_none());
        assert!(parsed(&["--network"]).unwrap().provider().is_some());

        let at = |text: &str| text.parse::<SocketAddr>().unwrap();
        assert!(grants.allows(&NetworkGrant::Listen(&at("127.0.0.1:80"))));
        assert!(!grants.allows(&NetworkGrant::Listen(&at("127.0.0.1:81"))));
        let tcp = ConnectTarget::tcp(at("127.0.0.1:81"));
        assert!(grants.allows(&NetworkGrant::Connect(&tcp)));
        let mut http = ConnectTarget {
            scheme: NetworkScheme::Http,
            host: "api.test".into(),
            endpoint: at("[::1]:82"),
        };
        assert!(grants.allows(&NetworkGrant::Connect(&http)));
        http.host = "other.test".into();
        assert!(!grants.allows(&NetworkGrant::Connect(&http)));
        for (port, allowed) in [(82, true), (83, false)] {
            let host = "api.test".into();
            let target = ResolveTarget { host, port };
            assert_eq!(grants.allows(&NetworkGrant::Resolve(&target)), allowed);
        }
    }

    #[test]
    fn other_flags_are_refused() {
        for flags in [
            &["--net-listen"][..],
            &["--net-listen=127.0.0.1:0"],
            &["--net-listen=192.0.2.1:80"],
            &["--net-connect=tcp,localhost,127.0.0.1:80"],
            &["--net-connect=https,api.test,127.0.0.1:80"],
            &["--net-connect=http,,127.0.0.1:80"],
            &["--net-host=api.test,192.0.2.1"],
            &["--net-host=api.test,127.0.0.1", "--net-host=api.test,::1"],
            &["--net-resolve=api.test,0"],
            &["--net-other=1"],
        ] {
            assert!(parsed(flags).is_err(), "{flags:?}");
        }
        assert!(NetworkGrants::default().parse(b"--net-\xff").is_err());
    }
}
