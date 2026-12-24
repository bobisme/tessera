//! The operations that need names or URLs: `resolve` and the HTTP client.
use super::{
    Capability, IoError,
    http::{HEAD_BYTES, Input, check_framing, protocol},
    network::{
        ConnectTarget, Exchange, Halt, Limits, Link, MAX_ADDRESSES, NetworkScheme, Progress,
        ResolveTarget, byte_limit, remaining,
    },
    network_state::{NetworkGrant, NetworkState},
};
use std::{
    net::{IpAddr, SocketAddr},
    time::Instant,
};
use ureq_proto::{
    BodyMode, client,
    http::{Request, header},
};
use url::Url;

const URL_BYTES: usize = 4096;
const MAX_REDIRECTS: usize = 4;

struct Destination {
    pub url: Url,
    pub scheme: NetworkScheme,
    pub host: String,
    pub port: u16,
}

impl Destination {
    pub fn parse(input: &str, base: Option<&Url>) -> Result<Self, IoError> {
        if input.len() > URL_BYTES {
            return Err(IoError::LimitExceeded);
        }
        let mut url = match base {
            Some(base) => base.join(input),
            None => Url::parse(input),
        }
        .map_err(|_| IoError::InvalidName)?;
        let scheme = match url.scheme() {
            "http" => NetworkScheme::Http,
            "https" => NetworkScheme::Https,
            _ => return Err(IoError::Denied),
        };
        if !url.username().is_empty() || url.password().is_some() {
            return Err(IoError::InvalidName);
        }
        url.set_fragment(None);
        if url.as_str().len() > URL_BYTES {
            return Err(IoError::LimitExceeded);
        }
        let host = match url.host().ok_or(IoError::InvalidName)? {
            url::Host::Domain(host) => host.to_owned(),
            url::Host::Ipv4(address) => address.to_string(),
            url::Host::Ipv6(address) => address.to_string(),
        };
        let port = url
            .port_or_known_default()
            .filter(|port| *port != 0)
            .ok_or(IoError::InvalidName)?;
        Ok(Self {
            url,
            scheme,
            host,
            port,
        })
    }
}

impl NetworkState<'_> {
    pub(crate) fn resolve(&mut self, host: &str, port: i64) -> Result<Vec<SocketAddr>, IoError> {
        let port = u16::try_from(port)
            .ok()
            .filter(|port| *port != 0)
            .ok_or(IoError::InvalidName)?;
        if host.len() > 253 {
            return Err(IoError::InvalidName);
        }
        let host = match host.parse::<IpAddr>() {
            Ok(ip) => ip.to_string(),
            Err(_) => {
                let url::Host::Domain(host) =
                    url::Host::parse(host).map_err(|_| IoError::InvalidName)?
                else {
                    return Err(IoError::InvalidName);
                };
                host
            }
        };
        self.resolve_at(ResolveTarget { host, port }, self.deadline())
    }

    fn resolve_at(
        &mut self,
        target: ResolveTarget,
        deadline: Instant,
    ) -> Result<Vec<SocketAddr>, IoError> {
        if !(self.allowed)(Capability::NetResolve, NetworkGrant::Resolve(&target)) {
            return Err(IoError::Denied);
        }
        let mut output = [SocketAddr::from(([0, 0, 0, 0], 0)); MAX_ADDRESSES];
        let count = self
            .transport
            .resolve(&target, &mut output, remaining(deadline)?)?;
        remaining(deadline)?;
        let output = output.get(..count).ok_or(IoError::LimitExceeded)?;
        if output.iter().any(|address| address.port() != target.port) {
            return Err(IoError::Denied);
        }
        if output.is_empty() {
            return Err(IoError::NotFound);
        }
        Ok(output.to_vec())
    }

    pub(crate) fn get(&mut self, url: &str, limit: i64) -> Result<HttpResponse, Halt> {
        let limit = byte_limit(limit)?;
        let (limits, progress) = self.begin();
        let (mut hop, mut url, mut exchange) = match progress {
            Progress::Get(hop, url, exchange) => (hop, url, exchange),
            _ => {
                let destination = Destination::parse(url, None)?;
                let exchange = self.request(&destination, limit, limits)?;
                (0, destination.url.into(), exchange)
            }
        };
        loop {
            let location = match exchange.attempt() {
                Ok(Fetched::Response(response)) => return Ok(response),
                Ok(Fetched::Redirect(location)) => location,
                Err(halt) => {
                    return Err(self.pause(halt, limits, Progress::Get(hop, url, exchange)));
                }
            };
            if hop == MAX_REDIRECTS {
                return Err(IoError::LimitExceeded.into());
            }
            let base = Url::parse(&url).map_err(|_| IoError::InvalidName)?;
            let destination = Destination::parse(&location, Some(&base))?;
            exchange = self.request(&destination, limit, limits)?;
            hop += 1;
            url = destination.url.into();
        }
    }

    fn request(
        &mut self,
        destination: &Destination,
        limit: usize,
        limits: Limits,
    ) -> Result<Exchange<Fetched>, IoError> {
        let deadline = Instant::now() + limits.blocking()?;
        let endpoints = match destination.host.parse::<IpAddr>() {
            Ok(ip) => vec![SocketAddr::from((ip, destination.port))],
            Err(_) => self.resolve_at(
                ResolveTarget {
                    host: destination.host.clone(),
                    port: destination.port,
                },
                deadline,
            )?,
        };
        // Choose the first address authorized by every participant.
        // Nothing after dial (including partial I/O) retries the request.
        let target = endpoints
            .into_iter()
            .map(|endpoint| ConnectTarget {
                endpoint,
                host: destination.host.clone(),
                scheme: destination.scheme,
            })
            .find(|target| (self.allowed)(Capability::NetConnect, NetworkGrant::Connect(target)))
            .ok_or(IoError::Denied)?;
        let stream = self.dial(&target, deadline)?;
        let url = destination.url.to_string();
        Ok(Exchange::new(stream, limits, move |link| {
            fetch(link, url, limit)
        }))
    }
}

/// What a client got.
pub(crate) enum Fetched {
    Response(HttpResponse),
    Redirect(String),
}

pub(crate) struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

async fn fetch(mut link: Link, url: String, limit: usize) -> Result<Fetched, IoError> {
    let request = Request::get(url)
        .header(header::CONNECTION, "close")
        .body(())
        .map_err(protocol)?;
    let mut call = client::Call::new(request).map_err(protocol)?.proceed();
    let mut output = [0; HEAD_BYTES];
    while !call.can_proceed() {
        let count = call.write(&mut output).map_err(protocol)?;
        if count == 0 {
            return Err(IoError::LimitExceeded);
        }
        link.send(&output[..count]).await?;
    }

    let Some(client::SendRequestResult::RecvResponse(mut call)) =
        call.proceed().map_err(protocol)?
    else {
        return Err(IoError::Protocol);
    };
    let mut input = Input::default();
    let response = input
        .head(&mut link, |bytes| call.try_response(bytes, false))
        .await?;
    let status = response.status();
    if status.is_informational() || status.as_u16() > 599 {
        return Err(IoError::Protocol);
    }
    check_framing(response.headers())?;
    if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
        let mut locations = response.headers().get_all(header::LOCATION).iter();
        if let Some(location) = locations.next() {
            let location = location.to_str().map_err(protocol)?;
            if locations.next().is_some() || location.is_empty() {
                return Err(IoError::Protocol);
            }
            if location.len() > URL_BYTES {
                return Err(IoError::LimitExceeded);
            }
            return Ok(Fetched::Redirect(location.to_owned()));
        }
    }
    let body = match call.proceed().ok_or(IoError::Protocol)? {
        client::RecvResponseResult::RecvBody(mut call) => {
            let mode = call.body_mode();
            input
                .body(&mut link, mode, limit, |bytes, output| {
                    let (used, produced) = call.read(bytes, output)?;
                    Ok((
                        used,
                        produced,
                        call.can_proceed() && mode != BodyMode::CloseDelimited,
                    ))
                })
                .await?
        }
        _ => Vec::new(),
    };
    Ok(Fetched::Response(HttpResponse {
        status: status.as_u16(),
        body,
    }))
}
