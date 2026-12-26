//! Seekable, bounded input. A server ignoring Range is read sequentially,
//! restarting only if a backwards seek leaves the current window.
use super::Shared;
use crate::net::Http;
use std::io::Read;
use std::sync::Arc;

const LIMIT: usize = 2 << 30;
const WINDOW: usize = 512 << 10;

pub struct Source {
    remote: Option<(Arc<Http>, String, Arc<Shared>)>,
    reader: Option<Box<dyn Read + Send>>,
    bytes: Vec<u8>,
    start: usize,
    pos: usize,
    end: usize,
    len: Option<usize>,
    ranges: bool,
    requests: usize,
}

fn number(n: &str) -> Result<usize, ()> {
    n.parse().map_err(|_| ())
}
fn range(s: &str, at: usize, length: Option<usize>) -> Result<(usize, usize), ()> {
    let (a, b) = s.strip_prefix("bytes ").and_then(|s| s.split_once('/')).ok_or(())?;
    let (lo, hi) = a.split_once('-').ok_or(())?;
    let end = number(hi)?.checked_add(1).ok_or(())?;
    let total = number(b)?;
    if number(lo)? != at
        || end <= at
        || end > total
        || total > LIMIT
        || end - at > WINDOW
        || length.is_some_and(|n| n != end - at)
    {
        return Err(());
    }
    Ok((end, total))
}

impl Source {
    pub(super) fn fetch(http: Arc<Http>, url: String, shared: Arc<Shared>) -> Result<Self, ()> {
        let mut s = Self {
            remote: Some((http, url, shared)),
            reader: None,
            bytes: Vec::new(),
            start: 0,
            pos: 0,
            end: 0,
            len: None,
            ranges: true,
            requests: 0,
        };
        s.request(0)?;
        Ok(s)
    }
    #[cfg(test)]
    pub fn test(bytes: &[u8]) -> Self {
        Self {
            remote: None,
            reader: None,
            bytes: bytes.to_vec(),
            start: 0,
            pos: 0,
            end: bytes.len(),
            len: Some(bytes.len()),
            ranges: true,
            requests: 0,
        }
    }
    fn request(&mut self, at: usize) -> Result<(), ()> {
        let (http, url, _) = self.remote.as_ref().ok_or(())?;
        self.requests += 1;
        if self.requests > 8192 {
            return Err(());
        }
        self.reader = None;
        let r = http.media_request(url, Some((at, at + WINDOW - 1))).map_err(|_| ())?;
        let header = |k: &str| r.headers().get(k).and_then(|h| h.to_str().ok());
        let n = header("content-length").map(number).transpose()?;
        let (start, end, len) = match r.status().as_u16() {
            206 => {
                let (end, len) = range(header("content-range").ok_or(())?, at, n)?;
                (at, end, Some(len))
            }
            200 => {
                self.ranges = false;
                (0, n.unwrap_or(LIMIT), n)
            }
            _ => return Err(()),
        };
        if end > LIMIT || self.len.is_some() && self.len != len {
            return Err(());
        }
        self.len = len;
        self.start = start;
        self.end = end;
        self.bytes.clear();
        self.reader = Some(Box::new(r.into_body().into_reader()));
        Ok(())
    }
    pub fn exact(&mut self, mut b: &mut [u8]) -> Result<(), ()> {
        while !b.is_empty() {
            let n = self.read(b)?;
            if n == 0 {
                return Err(());
            }
            b = &mut b[n..];
        }
        Ok(())
    }
    pub fn read(&mut self, b: &mut [u8]) -> Result<usize, ()> {
        loop {
            if self.remote.as_ref().is_some_and(|(_, _, s)| s.state.lock().unwrap().stop) {
                return Err(());
            }
            if self.pos >= self.len.unwrap_or(LIMIT) {
                return Ok(0);
            }
            let next = self.start + self.bytes.len();
            if (self.start..next).contains(&self.pos) {
                let n = b.len().min(next - self.pos);
                b[..n].copy_from_slice(&self.bytes[self.pos - self.start..][..n]);
                self.pos += n;
                return Ok(n);
            }
            if self.pos < self.start || self.ranges && self.pos >= self.end {
                self.request(if self.ranges { self.pos } else { 0 })?;
                continue;
            }
            if self.bytes.len() == WINDOW {
                self.start = next;
                self.bytes.clear();
            }
            let from = self.bytes.len();
            self.bytes.resize((from + 32768).min(WINDOW).min(self.end - self.start), 0);
            let read = self.reader.as_mut().ok_or(())?.read(&mut self.bytes[from..]);
            self.bytes.truncate(from + read.as_ref().copied().unwrap_or(0));
            let n = read.map_err(|_| ())?;
            if n == 0 {
                if self.len.is_some() {
                    return Err(());
                }
                self.len = Some(next);
                return Ok(0);
            }
        }
    }
    pub fn seek(&mut self, n: i64, how: i32) -> Result<i64, ()> {
        let base = match how {
            0 => 0,
            1 => self.pos as i64,
            2 => self.len.ok_or(())? as i64,
            65536 => return Ok(self.len.ok_or(())? as i64),
            _ => return Err(()),
        };
        let pos = base.checked_add(n).ok_or(())?;
        if !(0..=self.len.unwrap_or(LIMIT) as i64).contains(&pos) {
            return Err(());
        }
        self.pos = pos as usize;
        Ok(pos)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges_must_describe_the_requested_bytes() {
        assert_eq!(range("bytes 8-11/16", 8, Some(4)), Ok((12, 16)));
        for bad in [
            "bytes 0-11/16",
            "bytes 8-7/16",
            "bytes 8-16/16",
            "bytes 8-11/*",
            "bytes 8-10/16",
            "bytes 8-11/99999999999",
        ] {
            assert!(range(bad, 8, Some(4)).is_err());
        }
    }
    #[test]
    fn sequential_download_uses_one_window() {
        let mut s = Source::test(&[]);
        s.ranges = false;
        s.len = None;
        s.end = LIMIT;
        s.reader = Some(Box::new(std::io::repeat(7).take(WINDOW as u64 + 12)));
        s.seek(WINDOW as i64 + 8, 0).unwrap();
        let mut b = [0; 8];
        assert_eq!(s.read(&mut b), Ok(4));
        assert_eq!(b[..4], [7; 4]);
        assert!(s.bytes.capacity() <= WINDOW);
        assert_eq!(s.read(&mut b), Ok(0));
        assert_eq!(s.seek(0, 65536), Ok(WINDOW as i64 + 12));
    }
    #[test]
    fn bounded_seeks() {
        let mut s = Source::test(b"abcdef");
        assert_eq!(s.seek(0, 65536), Ok(6));
        assert_eq!(s.seek(-2, 2), Ok(4));
        assert!(s.seek(i64::MAX, 1).is_err());
        assert!(s.seek(-1, 0).is_err());
        let mut b = [0; 2];
        s.exact(&mut b).unwrap();
        assert_eq!(&b, b"ef");
        assert_eq!(s.read(&mut b), Ok(0));
        s.seek(1, 0).unwrap();
        s.exact(&mut b).unwrap();
        assert_eq!(&b, b"bc");
    }
}
