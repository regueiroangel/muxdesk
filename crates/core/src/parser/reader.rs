use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

/// Buffer size chosen to hold typical MKV/MP4 metadata headers in a single read
/// while keeping wasted read-ahead small when jumping over `mdat` or attachment payloads.
const BUFFER_CAPACITY: usize = 8 * 1024;

/// A position-tracking buffered reader over `File` that preserves its buffer on
/// in-window seeks, serves `stream_position()` with zero syscalls, and defers
/// OS `lseek` calls until the next actual read.
pub(crate) struct BufferedSeekReader {
    file: File,
    buf: Vec<u8>,
    /// File offset corresponding to `buf[0]`.
    buf_start: u64,
    /// Valid bytes currently buffered in `buf[..buf_len]`.
    buf_len: usize,
    /// Logical cursor position seen by callers.
    pos: u64,
    /// Actual OS file descriptor offset.
    file_pos: u64,
}

impl BufferedSeekReader {
    pub(crate) fn new(file: File) -> Self {
        Self {
            file,
            buf: vec![0u8; BUFFER_CAPACITY],
            buf_start: 0,
            buf_len: 0,
            pos: 0,
            file_pos: 0,
        }
    }

    #[inline]
    fn buf_end(&self) -> u64 {
        self.buf_start.saturating_add(self.buf_len as u64)
    }

    fn sync_file_pos(&mut self) -> io::Result<()> {
        if self.file_pos != self.pos {
            self.file_pos = self.file.seek(SeekFrom::Start(self.pos))?;
        }
        Ok(())
    }

    fn fill_buffer(&mut self) -> io::Result<usize> {
        self.sync_file_pos()?;
        let n = loop {
            match self.file.read(&mut self.buf) {
                Ok(n) => break n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        };
        self.buf_start = self.pos;
        self.buf_len = n;
        self.file_pos = self.file_pos.saturating_add(n as u64);
        Ok(n)
    }
}

impl Read for BufferedSeekReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }

        // Serve directly from buffer if `pos` lies strictly inside `[buf_start, buf_end)`.
        if self.pos >= self.buf_start && self.pos < self.buf_end() {
            let offset = (self.pos - self.buf_start) as usize;
            let avail = self.buf_len - offset;
            let to_copy = avail.min(out.len());
            out[..to_copy].copy_from_slice(&self.buf[offset..offset + to_copy]);
            self.pos += to_copy as u64;
            return Ok(to_copy);
        }

        // Large reads bypass the small internal buffer directly.
        if out.len() >= self.buf.len() {
            self.sync_file_pos()?;
            let n = loop {
                match self.file.read(out) {
                    Ok(n) => break n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                }
            };
            self.pos = self.pos.saturating_add(n as u64);
            self.file_pos = self.pos;
            self.buf_start = self.pos;
            self.buf_len = 0;
            return Ok(n);
        }

        let n = self.fill_buffer()?;
        if n == 0 {
            return Ok(0);
        }
        let to_copy = n.min(out.len());
        out[..to_copy].copy_from_slice(&self.buf[..to_copy]);
        self.pos += to_copy as u64;
        Ok(to_copy)
    }
}

impl Seek for BufferedSeekReader {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        match style {
            SeekFrom::Current(0) => Ok(self.pos),
            SeekFrom::Start(target) => {
                if target >= self.buf_start && target <= self.buf_end() {
                    self.pos = target;
                    Ok(target)
                } else if target <= i64::MAX as u64 {
                    self.pos = target;
                    self.buf_start = target;
                    self.buf_len = 0;
                    Ok(target)
                } else {
                    let p = self.file.seek(SeekFrom::Start(target))?;
                    self.file_pos = p;
                    self.pos = p;
                    self.buf_start = p;
                    self.buf_len = 0;
                    Ok(p)
                }
            }
            SeekFrom::Current(delta) => {
                let target = self.pos.checked_add_signed(delta).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "invalid seek to a negative or overflowing position",
                    )
                })?;
                self.seek(SeekFrom::Start(target))
            }
            SeekFrom::End(delta) => {
                let p = self.file.seek(SeekFrom::End(delta))?;
                self.file_pos = p;
                self.pos = p;
                self.buf_start = p;
                self.buf_len = 0;
                Ok(p)
            }
        }
    }

    fn stream_position(&mut self) -> io::Result<u64> {
        Ok(self.pos)
    }
}
