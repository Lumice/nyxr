//! Tap other applications separately. A device monitor includes our call,
//! even if it didn't when the share started (a speaker can change at any time).
//! PipeWire serials survive neither destruction nor replacement of a stream.

use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufReader, ErrorKind, Read};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering::Relaxed},
    mpsc,
};
use std::time::{Duration, Instant};

const UNAVAILABLE: &str = "Can't keep the call out of the sound. Share without sound or use PipeWire with WirePlumber.";
const TOOLS: &str = "To share sound, install PipeWire's pw-dump and pw-record tools and coreutils.";
type Res<T> = Result<T, String>;

fn number(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.parse().ok())
}

#[derive(Default)]
struct Graph {
    nodes: HashMap<u64, Value>,
    clients: HashMap<u64, Value>,
    links: HashMap<u64, (u64, u64)>,
}

impl Graph {
    fn update(&mut self, changes: Vec<Value>) -> Res<()> {
        for mut item in changes {
            let id = number(&item["id"]).ok_or(UNAVAILABLE)?;
            let info = &item["info"];
            match item["type"].as_str() {
                Some("PipeWire:Interface:Node") => {
                    self.nodes.insert(id, item["info"]["props"].take());
                }
                Some("PipeWire:Interface:Client") => {
                    self.clients.insert(id, item["info"]["props"].take());
                }
                Some("PipeWire:Interface:Link") => {
                    let from = number(&info["output-node-id"]).ok_or(UNAVAILABLE)?;
                    let to = number(&info["input-node-id"]).ok_or(UNAVAILABLE)?;
                    self.links.insert(id, (from, to));
                }
                None if info.is_null() => {
                    self.nodes.remove(&id);
                    self.clients.remove(&id);
                    self.links.remove(&id);
                }
                _ => {}
            }
        }
        Ok(())
    }

    // The PulseAudio bridge can put the application properties on the
    // client instead of the node. Never use the bridge's own security PID.
    fn client(&self, p: &Value) -> &Value {
        number(&p["client.id"]).and_then(|id| self.clients.get(&id)).unwrap_or(&Value::Null)
    }

    fn sees_call(&self) -> bool {
        self.nodes.values().any(|p| {
            let client = self.client(p);
            p["media.class"] == "Stream/Output/Audio"
                && [p, client].iter().any(|q| number(&q["application.process.id"]) == Some(std::process::id().into()))
                && (p["application.name"] == "nyxr"
                    || client["application.name"] == "nyxr"
                    || p["media.name"] == "Voice call")
        })
    }

    fn playback(&self, id: u64, p: &Value) -> Option<u64> {
        let client = self.client(p);
        let ours = |q: &Value| {
            number(&q["application.process.id"]) == Some(std::process::id().into())
                || q["application.name"] == "nyxr"
                || q["application.process.binary"] == "nyxr"
        };
        let pid = number(&p["application.process.id"]).or_else(|| number(&client["application.process.id"]))?;
        if p["media.class"] != "Stream/Output/Audio"
            || pid == 0
            || ours(p)
            || ours(client)
            || p["media.name"] == "Voice call"
            || !p["node.link-group"].is_null()
            || matches!(p["node.virtual"].as_str(), Some("true"))
            || p["node.virtual"] == true
            || self.links.values().any(|&(_, to)| to == id)
        {
            return None;
        }
        number(&p["object.serial"]).filter(|&s| s > 0)
    }

    /// Check actual routing too, in case the session manager ignored target.object.
    fn linked(&self, name: &str, serial: u64) -> Res<bool> {
        let Some((&input, _)) = self.nodes.iter().find(|(_, p)| p["node.name"] == name) else {
            return Ok(false);
        };
        let mut linked = false;
        for &(from, _) in self.links.values().filter(|&&(_, to)| to == input) {
            if self.nodes.get(&from).and_then(|p| self.playback(from, p)) != Some(serial) {
                return Err(UNAVAILABLE.into());
            }
            linked = true;
        }
        Ok(linked)
    }
}

struct Tool(Child);

impl Tool {
    fn start(name: &str, args: &[&str]) -> Res<(Self, UnixStream)> {
        let (reader, writer) = UnixStream::pair().map_err(|e| e.to_string())?;
        let mut command = Command::new(name);
        let parent = std::process::id();
        // Also stop on a sudden exit, before the sharing thread can clean up.
        // SAFETY: only system calls in the child between fork and exec.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::getppid() as u32 != parent {
                    return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
        let child = command
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::from(OwnedFd::from(writer)))
            .spawn()
            .map_err(|_| TOOLS)?;
        Ok((Self(child), reader))
    }
}
impl Drop for Tool {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Tap {
    name: String,
    _tool: Tool,
    ready: bool,
    audio: Audio,
}

struct Audio {
    pipe: UnixStream,
    began: Instant,
    linked: bool,
    bytes: Vec<u8>,
}

impl Tap {
    fn open(serial: u64) -> Res<Self> {
        let name = format!("nyxr-{}-{serial}", std::process::id());
        // Never allow a fallback to a microphone or a device mix, even when
        // the application quits between discovery and connection.
        let props = format!(
            "{{ node.name = {name} node.dont-fallback = true node.dont-move = true node.dont-reconnect = true }}"
        );
        let (tool, pipe) = Tool::start(
            "pw-record",
            &[
                "--raw",
                "--rate=48000",
                "--channels=2",
                "--format=s16",
                "--latency=20ms",
                "--target",
                &serial.to_string(),
                "-P",
                &props,
                "-",
            ],
        )?;
        pipe.set_nonblocking(true).map_err(|_| UNAVAILABLE)?;
        let audio = Audio { pipe, began: Instant::now(), linked: false, bytes: Vec::new() };
        Ok(Self { name, _tool: tool, ready: false, audio })
    }
}

impl Audio {
    fn mix(&mut self, out: &mut [f32; 1920], linked: bool) -> Res<()> {
        // Never send anything buffered before we verified the link. An
        // unexpected unlink must not turn into a different source.
        if self.linked && !linked {
            self.bytes.clear();
            self.began = Instant::now();
            self.linked = false;
        }
        let mut buf = [0; 8192];
        loop {
            match self.pipe.read(&mut buf) {
                // The application may have closed before pw-dump heard about it.
                Ok(0) if self.linked => {
                    self.linked = false;
                    self.bytes.clear();
                    self.began = Instant::now();
                    return Ok(());
                }
                Ok(0) if self.began.elapsed() < Duration::from_secs(1) => return Ok(()),
                Ok(0) => return Err(UNAVAILABLE.into()),
                Ok(n) if self.linked => self.bytes.extend_from_slice(&buf[..n]),
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => return Err(UNAVAILABLE.into()),
            }
        }
        self.linked = linked;
        if !self.linked && self.began.elapsed() > Duration::from_secs(3) {
            return Err(UNAVAILABLE.into());
        }
        let block = out.len() * 2;
        if self.bytes.len() >= block {
            // Discard whole old blocks after a stall. Keep partial samples.
            let at = (self.bytes.len() / block).saturating_sub(3) * block;
            for (dst, src) in out.iter_mut().zip(self.bytes[at..].as_chunks::<2>().0) {
                *dst += f32::from(i16::from_le_bytes(*src)) / 32768.;
            }
            self.bytes.drain(..at + block);
        }
        Ok(())
    }
}

/// 20 ms of interleaved stereo at 48 kHz, with no voice processing.
pub fn screen_sound(stop: &AtomicBool, mut take: impl FnMut(&[f32; 1920]) -> Res<()>) -> Res<()> {
    let (_monitor, pipe) = Tool::start("stdbuf", &["-oL", "pw-dump", "-m", "-N"])?;
    let (tx, rx) = mpsc::sync_channel(4);
    std::thread::Builder::new()
        .name("audio graph".into())
        .spawn(move || {
            let input = serde_json::Deserializer::from_reader(BufReader::new(pipe));
            for change in input.into_iter::<Vec<Value>>() {
                let Ok(change) = change else { break };
                if tx.send(change).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let mut graph = Graph::default();
    let mut taps = HashMap::<u64, Tap>::new();
    let mut due = Instant::now();
    let mut missing = Some(due);
    while !stop.load(Relaxed) {
        let mut changed = false;
        loop {
            match rx.try_recv() {
                Ok(change) => {
                    graph.update(change)?;
                    changed = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => return Err(UNAVAILABLE.into()),
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        if changed && !graph.sees_call() {
            taps.clear();
            missing.get_or_insert_with(Instant::now);
        } else if changed {
            missing = None;
            let sources: Vec<_> = graph.nodes.iter().filter_map(|(&id, p)| graph.playback(id, p)).collect();
            if sources.len() > 16 {
                return Err("Too many sounds to share. Close some apps and try again.".into());
            }
            taps.retain(|serial, _| sources.contains(serial));
            for serial in sources {
                if let std::collections::hash_map::Entry::Vacant(e) = taps.entry(serial) {
                    e.insert(Tap::open(serial)?);
                }
            }
            for (&serial, tap) in &mut taps {
                tap.ready = graph.linked(&tap.name, serial)?;
            }
        }
        if let Some(since) = missing {
            if since.elapsed() > Duration::from_secs(3) {
                return Err(UNAVAILABLE.into());
            }
        } else {
            let mut out = [0.; 1920];
            for tap in taps.values_mut() {
                tap.audio.mix(&mut out, tap.ready)?;
            }
            take(&out)?;
        }
        due = (due + Duration::from_millis(20)).max(Instant::now());
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_mix_samples_after_verification_and_drop_them_on_unlink() {
        use std::io::Write;

        let (pipe, mut writer) = UnixStream::pair().unwrap();
        pipe.set_nonblocking(true).unwrap();
        let mut audio = Audio { pipe, began: Instant::now(), linked: false, bytes: Vec::new() };
        let mut out = [0.; 1920];
        writer.write_all(&[0xff; 3840]).unwrap();
        audio.mix(&mut out, true).unwrap();
        assert_eq!(out, [0.; 1920]);
        let pair = [0, 0x40, 0, 0xc0].repeat(960);
        writer.write_all(&pair[..321]).unwrap();
        audio.mix(&mut out, true).unwrap();
        writer.write_all(&pair[321..]).unwrap();
        audio.mix(&mut out, true).unwrap();
        assert!(out.as_chunks::<2>().0.iter().all(|p| *p == [0.5, -0.5]));
        writer.write_all(&pair).unwrap();
        audio.mix(&mut out, false).unwrap();
        assert!(out.as_chunks::<2>().0.iter().all(|p| *p == [0.5, -0.5]));
    }

    fn app(id: u64, pid: u32) -> Value {
        json!({"id": id, "type": "PipeWire:Interface:Node", "info": {"props": {
            "object.serial": id+100, "application.process.id": pid.to_string(), "media.class": "Stream/Output/Audio"
        }}})
    }

    #[test]
    fn only_other_apps_even_after_a_speaker_change() {
        let mut graph = Graph::default();
        let mut call = app(1, std::process::id());
        call["info"]["props"]["application.name"] = json!("nyxr");
        let mut monitor = app(2, 77);
        monitor["info"]["props"]["media.class"] = json!("Audio/Sink");
        let mut unknown = app(3, 77);
        unknown["info"]["props"]["application.process.id"] = Value::Null;
        let mut bridge = app(4, 77);
        bridge["info"]["props"]["node.link-group"] = json!("loopback");
        graph.update(vec![call.clone(), monitor, unknown, bridge, app(5, 77)]).unwrap();
        assert!(graph.sees_call());
        let sources = |g: &Graph| g.nodes.iter().filter_map(|(&id, p)| g.playback(id, p)).collect::<Vec<_>>();
        assert_eq!(sources(&graph), vec![105]);
        graph.update(vec![json!({"id": 1, "info": null})]).unwrap();
        assert!(!graph.sees_call());
        call["id"] = json!(6);
        call["info"]["props"]["object.serial"] = json!(106);
        graph.update(vec![call]).unwrap();
        assert!(graph.sees_call());
        assert_eq!(sources(&graph), vec![105]);
    }

    #[test]
    fn pulse_client_identity_counts_even_when_the_node_has_a_different_pid() {
        let mut graph = Graph::default();
        let mut output = app(2, 77);
        output["info"]["props"]["client.id"] = json!(1);
        graph
            .update(vec![
                output,
                json!({"id":1, "type":"PipeWire:Interface:Client", "info":{"props":{
                    "application.process.id":std::process::id(), "application.name":"nyxr"
                }}}),
            ])
            .unwrap();
        assert!(graph.sees_call());
        assert_eq!(graph.playback(2, &graph.nodes[&2]), None);
    }

    #[test]
    fn reject_a_fallback_a_second_link_and_reused_node_ids() {
        let mut graph = Graph::default();
        graph.update(vec![app(1, std::process::id()), app(2, 77)]).unwrap();
        graph.nodes.insert(3, json!({"node.name": "tap"}));
        assert_eq!(graph.linked("tap", 102), Ok(false));
        graph
            .update(vec![json!({"id":4, "type":"PipeWire:Interface:Link",
            "info":{"output-node-id":2, "input-node-id":3}})])
            .unwrap();
        assert_eq!(graph.linked("tap", 102), Ok(true));
        graph.links.insert(5, (1, 3));
        assert!(graph.linked("tap", 102).is_err());
        graph.links.remove(&4);
        assert!(graph.linked("tap", 102).is_err());
        graph.links.insert(5, (2, 3));
        graph.nodes.get_mut(&2).unwrap()["object.serial"] = json!(555);
        assert!(graph.linked("tap", 102).is_err());
    }
}
