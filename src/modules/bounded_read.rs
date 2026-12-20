use super::{IoError, ProviderError};
use std::{io, str};

/// Edition 1 quota for file reads that omit a limit.
pub const DEFAULT_READ_LIMIT: usize = 8 * 1024 * 1024;
const CHUNK_SIZE: usize = 8 * 1024;
const MAX_INTERRUPTS: usize = 16;

/// The interpretation and maximum source byte count of one read request.
#[derive(Clone, Copy, Debug)]
pub enum ReadRequest {
    Bytes(usize),
    Text(usize),
}

#[derive(Debug)]
pub enum ReadOutput {
    Bytes(Vec<u8>),
    Text(String),
}

pub(crate) fn read(
    reader: &mut impl io::Read,
    request: ReadRequest,
    map_error: impl Fn(io::Error) -> IoError,
) -> Result<ReadOutput, ProviderError> {
    // An incomplete UTF-8 scalar contributes at most three carried bytes.
    let mut buffer = [0; CHUNK_SIZE + 3];
    let (limit, mut output) = match request {
        ReadRequest::Bytes(limit) => (limit, ReadOutput::Bytes(Vec::new())),
        ReadRequest::Text(limit) => (limit, ReadOutput::Text(String::new())),
    };
    let mut received = 0;
    let mut carried = 0;
    let mut interruptions = 0;
    loop {
        let remaining = limit - received;
        // Probe one extra byte to distinguish an exact-limit input from
        // overflow, even when the limit is zero.
        let capacity = remaining.clamp(1, CHUNK_SIZE);
        let start = carried;
        let n = match reader.read(&mut buffer[start..start + capacity]) {
            Ok(0) if carried != 0 => {
                return Err(IoError::InvalidUtf8(received - carried).into());
            }
            Ok(0) => return Ok(output),
            Ok(n) => n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                interruptions += 1;
                if interruptions == MAX_INTERRUPTS {
                    return Err(IoError::Interrupted.into());
                }
                continue;
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                return Err(IoError::NoProgress.into());
            }
            Err(error) => return Err(map_error(error).into()),
        };
        if n > remaining {
            return Err(IoError::LimitExceeded.into());
        }
        let chunk = &buffer[..start + n];
        carried = match &mut output {
            ReadOutput::Bytes(bytes) => {
                bytes.try_reserve(n).map_err(|_| IoError::Unavailable)?;
                bytes.extend_from_slice(chunk);
                0
            }
            ReadOutput::Text(text) => append_text(text, chunk, received - start)?,
        };
        buffer.copy_within(start + n - carried..start + n, 0);
        received += n;
        interruptions = 0;
    }
}

fn append_text(text: &mut String, chunk: &[u8], offset: usize) -> Result<usize, IoError> {
    let valid = match str::from_utf8(chunk) {
        Ok(valid) => valid,
        Err(error) if error.error_len().is_none() => {
            str::from_utf8(&chunk[..error.valid_up_to()]).expect("validated prefix")
        }
        Err(error) => return Err(IoError::InvalidUtf8(offset + error.valid_up_to())),
    };
    text.try_reserve(valid.len())
        .map_err(|_| IoError::Unavailable)?;
    text.push_str(valid);
    Ok(chunk.len() - valid.len())
}
