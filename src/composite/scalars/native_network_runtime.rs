use self::{
    network::{
        ConnectTarget, LoopbackTransport, NetworkScheme, ResolveTarget, SocketDeadline,
        SocketOwner, remaining,
    },
    network_state::{NetworkGrant, NetworkState},
};
use std::{
    collections::BTreeMap,
    net::{IpAddr, SocketAddr},
};

#[derive(Default)]
struct NativeNetworkGrants {
    bound: bool,
    hosts: BTreeMap<String, IpAddr>,
    connect: BTreeSet<ConnectTarget>,
    listen: BTreeSet<SocketAddr>,
    resolve: BTreeSet<ResolveTarget>,
}

impl NativeNetworkGrants {
    fn provider(&self) -> Option<LoopbackTransport> {
        self.bound.then(|| {
            self.hosts
                .iter()
                .fold(LoopbackTransport::default(), |transport, (host, ip)| {
                    transport.with_host(host.as_str(), *ip)
                })
        })
    }

    fn parse(&mut self, flag: &[u8]) -> Result<(), &'static str> {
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

    fn allows(&self, grant: &NetworkGrant<'_>) -> bool {
        match *grant {
            NetworkGrant::Connect(target) => self.connect.contains(target),
            NetworkGrant::Listen(endpoint) => self.listen.contains(endpoint),
            NetworkGrant::Resolve(target) => self.resolve.contains(target),
        }
    }
}

impl PackageCeiling {
    fn network_allows(&self, grant: &NetworkGrant<'_>) -> bool {
        match *grant {
            NetworkGrant::Connect(target) => {
                let addr = target.endpoint.to_string();
                let scheme = match target.scheme {
                    NetworkScheme::Tcp => "tcp",
                    NetworkScheme::Http => "http",
                    NetworkScheme::Https => "https",
                };
                self.net_connect.contains(&(scheme, &target.host, &addr))
            }
            NetworkGrant::Listen(endpoint) => {
                self.net_listen.contains(&endpoint.to_string().as_str())
            }
            NetworkGrant::Resolve(target) => {
                self.net_resolve.contains(&(&target.host, target.port))
            }
        }
    }
}

impl Bindings<'_> {
    pub(crate) fn network_call<T>(
        &mut self,
        capability: Capability,
        owner: SocketOwner,
        deadline: Option<Instant>,
        site: Site,
        operation: impl FnOnce(&mut NetworkState<'_>) -> Result<T, IoError>,
    ) -> Result<Result<T, IoError>, NativeFailure> {
        if !self.task_allows(capability) {
            return Ok(Err(IoError::Denied));
        }
        let deadline = if let Some(deadline) = deadline {
            let host = std::time::Instant::now();
            let now = self
                .provider
                .monotonic_now()
                .map_err(|failure| failure.at_site(site))?;
            let deadline = SocketDeadline::new(deadline, &now, host)
                .map_err(|failure| failure.at_site(site))?;
            if remaining(deadline.host).is_err() {
                return Ok(Err(IoError::TimedOut));
            }
            Some(deadline.host)
        } else {
            None
        };
        let rights = self.task_rights.as_ref();
        let allowed = |capability: Capability, grant: NetworkGrant<'_>| {
            rights.is_none_or(|rights| rights.contains(capability.name()))
                && self.grants.network.allows(&grant)
                && self
                    .packages
                    .iter()
                    .all(|ceiling| ceiling.network_allows(&grant))
        };
        let transport = self.provider.network().ok_or_else(|| {
            site.fail(
                FailureClass::MissingProvider,
                format!("no provider bound for {}", capability.name()),
            )
            .with_target("provider")
        })?;
        Ok(operation(&mut NetworkState {
            transport,
            sockets: &mut self.sockets,
            allowed: &allowed,
            owner,
            task_deadline: deadline,
        }))
    }

    pub(crate) fn close_task_sockets(&mut self, path: &crate::task::Path) {
        self.sockets.close_owner(path);
    }

    pub(crate) fn close_scope_sockets(&mut self, scope: u64) {
        self.sockets.close_scope(scope);
    }
}
