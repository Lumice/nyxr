//! Fluxer plans large attachments first. Stream each part to its own URL
//! without the API session, then post just the resulting keys in the message.

use crate::model::{id, oid, Id};
use crate::net::Http;
use serde::Deserialize;
use serde_json::{json, Value};
use std::fs::File;
use std::io::{self, Read, Seek};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

#[derive(Clone)]
pub enum Source {
    Memory(Arc<Vec<u8>>),
    Disk(Arc<File>, u64, Option<SystemTime>),
}

impl Source {
    pub fn len(&self) -> u64 {
        match self {
            Self::Memory(bytes) => bytes.len() as u64,
            Self::Disk(_, size, _) => *size,
        }
    }

    fn check(&self) -> Result<(), String> {
        if let Self::Disk(file, size, modified) = self {
            let meta = file.metadata().map_err(|e| e.to_string())?;
            if meta.len() != *size || meta.modified().ok() != *modified {
                return Err("The file changed. Attach it again.".into());
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct Cancel(AtomicU8);

impl Cancel {
    pub fn available(&self) -> bool {
        self.0.load(Ordering::Acquire) == 0
    }

    pub fn stop(&self) {
        let _ = self.0.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire);
    }

    fn check(&self) -> Result<(), String> {
        if self.available() {
            Ok(())
        } else {
            Err("Upload cancelled.".into())
        }
    }
}

#[derive(Deserialize)]
struct Plans {
    attachments: Vec<Plan>,
}

#[derive(Deserialize)]
struct Plan {
    #[serde(deserialize_with = "id")]
    id: Id,
    filename: String,
    upload_mode: String,
    upload_filename: String,
    content_type: String,
    #[serde(deserialize_with = "id")]
    file_size: u64,
    #[serde(default)]
    upload_url: String,
    #[serde(default)]
    upload_id: String,
    #[serde(default, deserialize_with = "oid")]
    part_size: u64,
    #[serde(default)]
    parts: Vec<Part>,
}

#[derive(Deserialize)]
struct Part {
    #[serde(deserialize_with = "id")]
    part_number: u64,
    upload_url: String,
}

struct Transfer<'a> {
    cancel: &'a Cancel,
    tell: &'a dyn Fn(u8),
    total: u64,
    done: u64,
    percent: u8,
}

struct Stream<'a, 'b> {
    input: &'a mut dyn Read,
    progress: &'a mut Transfer<'b>,
}

impl Read for Stream<'_, '_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let p = &mut self.progress;
        if !p.cancel.available() {
            return Err(io::Error::other("Upload cancelled."));
        }
        let n = self.input.read(buf)?;
        p.done += n as u64;
        let pct = (p.done * 100 / p.total.max(1)) as u8;
        if pct != p.percent {
            p.percent = pct;
            (p.tell)(pct);
        }
        Ok(n)
    }
}

const INVALID: &str = "Invalid upload plan. Try sending again.";

/// A file never goes out in the open when the instance itself is reached over HTTPS.
fn allowed(api: &str, to: &str) -> bool {
    to.starts_with("https://") || (to.starts_with("http://") && !api.starts_with("https://"))
}

impl Transfer<'_> {
    fn send(&mut self, h: &Http, source: &Source, plan: &Plan) -> Result<(), String> {
        source.check()?;
        let mut input: Box<dyn Read + '_> = match source {
            Source::Memory(bytes) => Box::new(bytes.as_slice()),
            Source::Disk(file, ..) => {
                let mut file = file.as_ref();
                file.rewind().map_err(|e| e.to_string())?;
                Box::new(file)
            }
        };
        let size = source.len();
        if plan.file_size != size || plan.upload_filename.is_empty() || plan.content_type.is_empty() {
            return Err(INVALID.into());
        }
        let one;
        let (part_size, parts) = match plan.upload_mode.as_str() {
            "singlepart" => {
                one = [Part { part_number: 1, upload_url: plan.upload_url.clone() }];
                (size, one.as_slice())
            }
            "multipart"
                if !plan.upload_id.is_empty()
                    && plan.part_size > 0
                    && plan.parts.len() <= 10_000
                    && size.div_ceil(plan.part_size) == plan.parts.len() as u64 =>
            {
                (plan.part_size, plan.parts.as_slice())
            }
            _ => return Err(INVALID.into()),
        };
        let mut left = size;
        for (i, part) in parts.iter().enumerate() {
            self.cancel.check()?;
            if part.part_number != i as u64 + 1 || !allowed(&h.api, &part.upload_url) {
                return Err(INVALID.into());
            }
            let n = left.min(part_size);
            let mut chunk = input.by_ref().take(n);
            let mut stream = Stream { input: &mut chunk, progress: self };
            let put = h
                .agent
                .put(&part.upload_url)
                .config()
                .timeout_global(None)
                .timeout_send_body(Some(Duration::from_secs(120 + n / 20_000)))
                .timeout_recv_response(Some(Duration::from_secs(300)))
                .build()
                .header("Content-Type", &plan.content_type)
                .header("Content-Length", n);
            let result = put.send(ureq::SendBody::from_reader(&mut stream));
            self.cancel.check()?;
            // Errors from the transport can contain the signed address.
            let response = result.map_err(|_| "Upload interrupted. Try sending again.")?;
            if !response.status().is_success() || chunk.limit() != 0 {
                return Err("The file did not upload. Try sending again.".into());
            }
            left -= n;
        }
        source.check()
    }
}

pub enum Destination {
    Chat(Id),
    Forum(Id),
}

pub fn send(
    h: &Http,
    to: Destination,
    mut body: Value,
    files: &[(String, Source)],
    cancel: &Cancel,
    tell: &dyn Fn(u8),
) -> Result<Vec<u8>, String> {
    let (channel, endpoint, message) = match to {
        Destination::Chat(id) => (id, "messages", &mut body),
        Destination::Forum(id) => (id, "threads", &mut body["message"]),
    };
    let path = format!("/channels/{channel}/attachments");
    let mut request = Vec::new();
    let mut total = 0;
    for (i, (name, source)) in files.iter().enumerate() {
        source.check()?;
        total += source.len();
        request.push(json!({"id":i.to_string(), "filename":name, "file_size":source.len(), "content_type":"application/octet-stream"}));
    }
    cancel.check()?;
    let response = h.call("POST", &path, Some(json!({"attachments":request})))?;
    let mut plans = serde_json::from_slice::<Plans>(&response).map_err(|_| INVALID)?.attachments;
    drop(response);
    plans.sort_by_key(|p| p.id);
    let uploads: Vec<_> = plans
        .iter()
        .filter(|p| p.upload_mode == "multipart")
        .map(|p| json!({"upload_filename":p.upload_filename, "upload_id":p.upload_id}))
        .collect();
    let finish = |action| h.call("POST", &format!("{path}/{action}"), Some(json!({"uploads":uploads})));
    let transfer = || -> Result<(), String> {
        if plans.len() != files.len() {
            return Err(INVALID.into());
        }
        let mut progress = Transfer { cancel, tell, total, done: 0, percent: 0 };
        for (i, ((name, source), plan)) in files.iter().zip(&plans).enumerate() {
            if plan.id != i as Id || *name != plan.filename {
                return Err(INVALID.into());
            }
            progress.send(h, source, plan)?;
        }
        cancel.check()?;
        if !uploads.is_empty() {
            finish("complete")?;
        }
        Ok(())
    };
    if let Err(e) = transfer() {
        if !uploads.is_empty() {
            let _ = finish("abort");
        }
        cancel.check()?;
        return Err(e);
    }
    for (i, plan) in plans.into_iter().enumerate() {
        let meta = &mut message["attachments"][i];
        meta["upload_filename"] = plan.upload_filename.into();
        meta["file_size"] = plan.file_size.into();
        meta["content_type"] = plan.content_type.into();
    }
    // Once the message request has started it cannot be recalled here.
    cancel.0.compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire).map_err(|_| "Upload cancelled.")?;
    h.call("POST", &format!("/channels/{channel}/{endpoint}"), Some(body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn files_stay_encrypted_when_the_instance_is() {
        assert!(allowed("https://api.example", "https://files.example/a"));
        assert!(!allowed("https://api.example", "http://files.example/a"));
        assert!(allowed("http://127.0.0.1:1", "http://127.0.0.1:1/a"));
        assert!(!allowed("http://127.0.0.1:1", "file:///etc/passwd"));
    }

    #[test]
    fn cancellation_stops_reading_at_the_next_buffer() {
        let cancel = Cancel::default();
        let pct = Cell::new(0);
        let mut transfer = Transfer { cancel: &cancel, tell: &|n| pct.set(n), total: 40, done: 0, percent: 0 };
        let mut input = &[1u8; 40][..];
        let mut stream = Stream { input: &mut input, progress: &mut transfer };
        let mut buf = [0; 10];
        assert_eq!(stream.read(&mut buf).unwrap(), 10);
        assert_eq!(pct.get(), 25);
        cancel.stop();
        assert!(stream.read(&mut buf).is_err());
        assert_eq!(input.len(), 30);
    }
}
