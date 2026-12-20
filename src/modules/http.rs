//! One HTTP/1.x exchange per connection, framed by ureq-proto.
use super::{
    IoError,
    network::{MAX_BODY_BYTES, NetworkScheme, NetworkStream, Timed},
};
use std::{
    io::{self, Read, Write},
    time::Instant,
};
use ureq_proto::{
    BodyMode, client,
    http::{HeaderMap, Method, Request, Response, StatusCode, header},
    server,
};
use url::Url;

const HEAD_BYTES: usize = 8 * 1024;
const BODY_OVERHEAD: usize = 64 * 1024;
const URL_BYTES: usize = 4096;
pub(crate) const MAX_REDIRECTS: usize = 4;

pub(crate) struct Destination {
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

pub(crate) struct HttpRequest {
    pub method: String,
    pub target: String,
    pub body: Vec<u8>,
}

pub(crate) struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

pub(crate) enum GetResult {
    Response(HttpResponse),
    Redirect(String),
}

pub(crate) fn get(
    stream: &mut dyn NetworkStream,
    destination: &Destination,
    limit: usize,
    deadline: Instant,
) -> Result<GetResult, IoError> {
    let request = Request::get(destination.url.as_str())
        .header(header::CONNECTION, "close")
        .body(())
        .map_err(protocol)?;
    let mut call = client::Call::new(request).map_err(protocol)?.proceed();
    let mut output = [0; HEAD_BYTES];
    let mut stream = Timed(stream, deadline);
    while !call.can_proceed() {
        let count = call.write(&mut output).map_err(protocol)?;
        if count == 0 {
            return Err(IoError::LimitExceeded);
        }
        stream.write_all(&output[..count])?;
    }
    stream.flush()?;

    let Some(client::SendRequestResult::RecvResponse(mut call)) =
        call.proceed().map_err(protocol)?
    else {
        return Err(IoError::Protocol);
    };
    let mut input = Input::default();
    let response = input.head(&mut stream, |bytes| call.try_response(bytes, false))?;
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
            return Ok(GetResult::Redirect(location.to_owned()));
        }
    }
    let body = match call.proceed().ok_or(IoError::Protocol)? {
        client::RecvResponseResult::RecvBody(mut call) => {
            let mode = call.body_mode();
            input.body(&mut stream, mode, limit, |bytes, output| {
                let (used, produced) = call.read(bytes, output)?;
                Ok((
                    used,
                    produced,
                    call.can_proceed() && mode != BodyMode::CloseDelimited,
                ))
            })?
        }
        _ => Vec::new(),
    };
    Ok(GetResult::Response(HttpResponse {
        status: status.as_u16(),
        body,
    }))
}

pub(crate) struct PendingReply {
    stream: Box<dyn NetworkStream>,
    reply: server::Reply<server::state::ProvideResponse>,
    head: bool,
}

pub(crate) fn receive(
    mut stream: Box<dyn NetworkStream>,
    limit: usize,
    deadline: Instant,
) -> Result<(HttpRequest, PendingReply), IoError> {
    let mut reply = server::Reply::new().map_err(protocol)?;
    let mut input = Input::default();
    let mut timed = Timed(stream.as_mut(), deadline);
    let request = input.head(&mut timed, |bytes| reply.try_request(bytes))?;
    check_framing(request.headers())?;
    let uri = request.uri();
    let target = uri.path_and_query().ok_or(IoError::Protocol)?.as_str();
    if uri.scheme().is_some()
        || uri.authority().is_some()
        || !target.starts_with('/')
        || request.method() == Method::CONNECT
        || request.headers().contains_key(header::UPGRADE)
    {
        return Err(IoError::Protocol);
    }
    let (body, reply) = match reply.proceed().ok_or(IoError::Protocol)? {
        server::RecvRequestResult::Send100(_) => return Err(IoError::Protocol),
        server::RecvRequestResult::ProvideResponse(reply) => (Vec::new(), reply),
        server::RecvRequestResult::RecvBody(mut reply) => {
            let mode = reply.body_mode();
            let body = input.body(&mut timed, mode, limit, |bytes, output| {
                let (used, produced) = reply.read(bytes, output)?;
                Ok((used, produced, reply.is_ended()))
            })?;
            (body, reply.proceed().map_err(protocol)?)
        }
    };
    let head = request.method() == Method::HEAD;
    let request = HttpRequest {
        method: request.method().to_string(),
        target: target.to_owned(),
        body,
    };
    Ok((
        request,
        PendingReply {
            stream,
            reply,
            head,
        },
    ))
}

impl PendingReply {
    /// Ownership is consumed before the first write. Short writes continue
    /// at the unwritten offset; an error drops the connection.
    pub fn respond(self, status: i64, body: &[u8], deadline: Instant) -> Result<(), IoError> {
        let Self {
            mut stream,
            reply,
            head,
        } = self;
        let status = u16::try_from(status)
            .ok()
            .filter(|status| (200..=599).contains(status))
            .and_then(|status| StatusCode::from_u16(status).ok())
            .ok_or(IoError::Protocol)?;
        if body.len() > MAX_BODY_BYTES {
            return Err(IoError::LimitExceeded);
        }
        let body_forbidden = matches!(status.as_u16(), 204 | 205 | 304);
        if body_forbidden && !body.is_empty() {
            return Err(IoError::Protocol);
        }
        let mut response = Response::builder()
            .status(status)
            .header(header::CONNECTION, "close");
        if !matches!(status.as_u16(), 204 | 304) {
            response = response.header(header::CONTENT_LENGTH, body.len());
        }
        let response = response.body(()).map_err(protocol)?;
        let mut reply = reply.provide(response).map_err(protocol)?;
        let mut stream = Timed(stream.as_mut(), deadline);
        let mut output = [0; HEAD_BYTES];
        while !reply.is_finished() {
            let count = reply.write(&mut output).map_err(protocol)?;
            if count == 0 {
                return Err(IoError::LimitExceeded);
            }
            stream.write_all(&output[..count])?;
        }
        if let server::SendResponseResult::SendBody(mut reply) = reply.proceed() {
            if !head && !body_forbidden && !body.is_empty() {
                reply.consume_direct_write(body.len()).map_err(protocol)?;
                stream.write_all(body)?;
            }
            if !reply.is_finished() {
                return Err(IoError::Protocol);
            }
        }
        stream.flush()?;
        Ok(())
    }
}

fn protocol(_: impl std::fmt::Display) -> IoError {
    IoError::Protocol
}

fn check_framing(headers: &HeaderMap) -> Result<(), IoError> {
    let length = headers.get_all(header::CONTENT_LENGTH).iter().count();
    let mut coding = headers.get_all(header::TRANSFER_ENCODING).iter();
    if length > 1
        || coding.next().is_some_and(|value| {
            length != 0
                || !value.as_bytes().eq_ignore_ascii_case(b"chunked")
                || coding.next().is_some()
        })
    {
        return Err(IoError::Protocol);
    }
    Ok(())
}

struct Input {
    bytes: [u8; HEAD_BYTES],
    length: usize,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            bytes: [0; HEAD_BYTES],
            length: 0,
        }
    }
}

impl Input {
    fn consume(&mut self, used: usize) {
        self.bytes.copy_within(used..self.length, 0);
        self.length -= used;
    }

    fn fill(&mut self, stream: &mut impl Read, budget: &mut usize) -> Result<bool, IoError> {
        let size = (self.bytes.len() - self.length).min(*budget);
        if size == 0 {
            return Err(IoError::LimitExceeded);
        }
        let count = loop {
            match stream.read(&mut self.bytes[self.length..self.length + size]) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => break result?,
            }
        };
        self.length += count;
        *budget -= count;
        Ok(count != 0)
    }

    fn head<T>(
        &mut self,
        stream: &mut impl Read,
        mut parse: impl FnMut(&[u8]) -> Result<(usize, Option<T>), ureq_proto::Error>,
    ) -> Result<T, IoError> {
        let mut budget = HEAD_BYTES;
        loop {
            let (used, result) = parse(&self.bytes[..self.length]).map_err(protocol)?;
            self.consume(used);
            if let Some(head) = result {
                return Ok(head);
            }
            if used == 0 && !self.fill(stream, &mut budget)? {
                return Err(IoError::Protocol);
            }
        }
    }

    fn body(
        &mut self,
        stream: &mut impl Read,
        mode: BodyMode,
        limit: usize,
        mut decode: impl FnMut(&[u8], &mut [u8]) -> Result<(usize, usize, bool), ureq_proto::Error>,
    ) -> Result<Vec<u8>, IoError> {
        if matches!(mode, BodyMode::LengthDelimited(length) if length > limit as u64) {
            return Err(IoError::LimitExceeded);
        }
        let mut body = Vec::new();
        let mut output = [0; HEAD_BYTES];
        let mut budget = limit + BODY_OVERHEAD;
        loop {
            // One fixed-buffer probe beyond the limit detects overflow
            // without ever appending the excess byte to the result.
            let size = (limit - body.len() + 1).min(output.len());
            let (used, produced, done) =
                decode(&self.bytes[..self.length], &mut output[..size]).map_err(protocol)?;
            if produced > limit - body.len() {
                return Err(IoError::LimitExceeded);
            }
            let length = body.len() + produced;
            if length > body.capacity() {
                let capacity = length.max(body.capacity().saturating_mul(2)).min(limit);
                body.try_reserve_exact(capacity - body.len())
                    .map_err(|_| IoError::LimitExceeded)?;
            }
            body.extend_from_slice(&output[..produced]);
            self.consume(used);
            if done {
                return Ok(body);
            }
            if used == 0 && produced == 0 && !self.fill(stream, &mut budget)? {
                return if mode == BodyMode::CloseDelimited {
                    Ok(body)
                } else {
                    Err(IoError::Protocol)
                };
            }
        }
    }
}
