use super::*;

pub const MAX_BYTES: usize = 16 * 1024 * 1024;
pub(super) const MAX_EVENTS: usize = 100_000;
const MAX_LINKS: usize = 250_000;

fn put(mut n: u64, out: &mut Vec<u8>) {
    while n >= 128 {
        out.push((n as u8) | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

fn take(bytes: &mut &[u8]) -> Result<u64, &'static str> {
    let mut value = 0;
    for i in 0..10 {
        let (&byte, rest) = bytes.split_first().ok_or("short varint")?;
        *bytes = rest;
        if (i == 9 && byte > 1) || (i > 0 && byte == 0) {
            return Err("invalid varint");
        }
        value |= u64::from(byte & 127) << (7 * i);
        if byte < 128 {
            return Ok(value);
        }
    }
    Err("invalid varint")
}

fn code(bytes: &mut &[u8]) -> Result<u32, &'static str> {
    take(bytes)?.try_into().map_err(|_| "event code overflow")
}

fn frame(out: &mut Vec<u8>, tag: u8, body: &[u8]) -> Result<(), &'static str> {
    put(body.len() as u64 + 1, out);
    out.push(tag);
    if body.len() > MAX_BYTES.saturating_sub(out.len()) {
        return Err("run exceeds byte budget");
    }
    out.extend_from_slice(body);
    Ok(())
}

/// Low-level codec for already authorized data. It does not grant access to
/// an existing recording or authorize arbitrary metadata and labels.
pub fn encode(
    header: &Header,
    events: &[Event],
    trailer: Option<&Trailer>,
) -> Result<Vec<u8>, &'static str> {
    header.check()?;
    let mut out = vec![];
    frame(
        &mut out,
        1,
        &serde_json::to_vec(header).map_err(|_| "invalid header")?,
    )?;
    let mut remaining = MAX_LINKS;
    if events.len() > MAX_EVENTS {
        return Err("too many events");
    }
    for e in events {
        header.check_tick(e)?;
        remaining = remaining
            .checked_sub(e.links.len())
            .ok_or("too many links")?;
        let mut body = vec![];
        for field in [
            e.id.producer as u64,
            e.id.sequence,
            e.kind.into(),
            e.invocation.into(),
            e.work.into(),
            e.attempt.into(),
            e.clock.into(),
            e.tick,
            e.links.len() as u64,
        ] {
            put(field, &mut body);
        }
        for &(role, id) in &e.links {
            put(role.into(), &mut body);
            put(id.producer.into(), &mut body);
            put(id.sequence, &mut body);
        }
        put(e.outcome.into(), &mut body);
        frame(&mut out, 2, &body)?;
    }
    if let Some(t) = trailer {
        frame(
            &mut out,
            3,
            &serde_json::to_vec(t).map_err(|_| "invalid trailer")?,
        )?;
    }
    Ok(out)
}

fn event(mut b: &[u8], remaining: &mut usize, unknown: &mut bool) -> Result<Event, &'static str> {
    let id = Id {
        producer: code(&mut b)?,
        sequence: take(&mut b)?,
    };
    let kind = code(&mut b)?;
    let invocation = code(&mut b)?;
    let work = code(&mut b)?;
    let attempt = code(&mut b)?;
    let clock = code(&mut b)?;
    let tick = take(&mut b)?;
    let count = code(&mut b)? as usize;
    *remaining = remaining.checked_sub(count).ok_or("too many links")?;
    let mut links = vec![];
    for _ in 0..count {
        links.push((
            code(&mut b)?,
            Id {
                producer: code(&mut b)?,
                sequence: take(&mut b)?,
            },
        ));
    }
    let outcome = code(&mut b)?;
    while !b.is_empty() {
        let tag = code(&mut b)?;
        *unknown |= tag & 1 != 0;
        let length = code(&mut b)? as usize;
        b = b.get(length..).ok_or("short extension")?;
    }
    Ok(Event {
        id,
        kind,
        invocation,
        work,
        attempt,
        clock,
        tick,
        links,
        outcome,
    })
}

/// Never expose raw malformed fields in diagnostics.
pub fn decode(mut bytes: &[u8]) -> Result<Run, &'static str> {
    if bytes.len() > MAX_BYTES {
        return Err("run exceeds byte budget");
    }
    let mut header: Option<Header> = None;
    let mut trailer = None;
    let mut events = vec![];
    let mut truncated = false;
    let mut unknown_required = false;
    let mut remaining = MAX_LINKS;
    while !bytes.is_empty() {
        if trailer.is_some() {
            return Err("data after trailer");
        }
        let length = match take(&mut bytes) {
            Ok(n) if n > MAX_BYTES as u64 => return Err("frame exceeds byte budget"),
            Ok(n) => n as usize,
            Err("short varint") => {
                truncated = true;
                break;
            }
            Err(e) => return Err(e),
        };
        let Some((body, rest)) = bytes.split_at_checked(length) else {
            truncated = true;
            break;
        };
        bytes = rest;
        let (&tag, body) = body.split_first().ok_or("empty frame")?;
        if header.is_none() && tag != 1 {
            return Err("header must come first");
        }
        match tag {
            1 if header.is_none() => {
                let h: Header = serde_json::from_slice(body).map_err(|_| "invalid event header")?;
                h.check()?;
                header = Some(h);
            }
            1 => return Err("duplicate header"),
            2 => {
                if events.len() >= MAX_EVENTS {
                    return Err("too many events");
                }
                let event = event(body, &mut remaining, &mut unknown_required)?;
                header
                    .as_ref()
                    .ok_or("header must come first")?
                    .check_tick(&event)?;
                events.push(event);
            }
            3 => trailer = Some(serde_json::from_slice(body).map_err(|_| "invalid event trailer")?),
            _ => unknown_required |= tag & 1 != 0,
        }
    }
    Ok(Run {
        header: header.ok_or("missing complete header")?,
        events,
        trailer,
        truncated,
        unknown_required,
    })
}
