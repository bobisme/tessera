use std::io::{self, Write};

/// A failed full write and the prefix the writer reported accepting. The
/// count describes progress, not durability.
#[derive(Debug)]
pub struct WriteAllError {
    pub written: usize,
    pub source: io::Error,
}

impl std::fmt::Display for WriteAllError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "write failed after {} bytes: {}",
            self.written, self.source
        )
    }
}

impl std::error::Error for WriteAllError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// Write the full byte slice, retrying interruptions and advancing by the
/// count returned by each write. Zero progress fails; this does not flush,
/// sync, or close the writer.
pub fn write_all(writer: &mut (impl Write + ?Sized), bytes: &[u8]) -> Result<(), WriteAllError> {
    let mut written = 0;
    while written < bytes.len() {
        let remaining = &bytes[written..];
        let source = match writer.write(remaining) {
            Ok(0) => io::ErrorKind::WriteZero.into(),
            Ok(count) if count <= remaining.len() => {
                written += count;
                continue;
            }
            Ok(_) => io::Error::other("writer returned more bytes than supplied"),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => error,
        };
        return Err(WriteAllError { written, source });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct Writer {
        steps: VecDeque<io::Result<usize>>,
        accepted: Vec<u8>,
    }

    impl Write for Writer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let count = self.steps.pop_front().expect("unexpected write")?;
            self.accepted.extend_from_slice(&bytes[..count]);
            Ok(count)
        }

        fn flush(&mut self) -> io::Result<()> {
            panic!("write_all must not flush");
        }
    }

    #[test]
    fn write_all_advances_by_bytes_and_retries_interruptions() {
        let mut writer = Writer {
            steps: [Ok(1), Err(io::ErrorKind::Interrupted.into()), Ok(2)].into(),
            accepted: Vec::new(),
        };
        write_all(&mut writer, &[]).unwrap();
        write_all(&mut writer, "é!".as_bytes()).unwrap();
        assert_eq!(writer.accepted, "é!".as_bytes());
        assert!(writer.steps.is_empty());
    }

    #[test]
    fn write_all_reports_the_prefix_on_zero_progress_or_error() {
        for (second, kind) in [
            (Ok(0), io::ErrorKind::WriteZero),
            (
                Err(io::ErrorKind::BrokenPipe.into()),
                io::ErrorKind::BrokenPipe,
            ),
        ] {
            let mut writer = Writer {
                steps: [Ok(2), second].into(),
                accepted: Vec::new(),
            };
            let error = write_all(&mut writer, b"abcdef").unwrap_err();
            assert_eq!(error.written, 2);
            assert_eq!(error.source.kind(), kind);
            assert_eq!(writer.accepted, b"ab");
            assert!(writer.steps.is_empty());
        }
    }
}
