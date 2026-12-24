//! The server's side of one HTTP/1.x exchange per connection, and what both
//! sides share. Framed by ureq-proto.
use super::{
    IoError,
    network::{MAX_BODY_BYTES, NetworkStream, Timed},
};
use std::{
    io::{self, Read, Write},
    time::Instant,
};
use ureq_proto::{
    BodyMode,
    http::{HeaderMap, Method, Response, StatusCode, header},
    server,
};

pub(super) const HEAD_BYTES: usize = 8 * 1024;
const BODY_OVERHEAD: usize = 64 * 1024;
pub(crate) struct HttpRequest {
    pub method: String,
    pub target: String,
    pub body: Vec<u8>,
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

pub(super) fn protocol(_: impl std::fmt::Display) -> IoError {
    IoError::Protocol
}

pub(super) fn check_framing(headers: &HeaderMap) -> Result<(), IoError> {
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

pub(super) struct Input {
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

    pub(super) fn head<T>(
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

    pub(super) fn body(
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
