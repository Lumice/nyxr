//! What Fluxer's clients tell each other in a call: which kinds of picture each can
//! show. Whoever shares a screen sends one that all who watch understand.

use super::video::Codec;
use super::wire::{In, Out};
use serde_json::{json, Value};

const TOPIC: &str = "fluxer.rtc.codec-negotiation.v1";
/// LiveKit's channel for what must arrive.
pub const CHANNEL: &str = "_reliable";

/// "This is what I can show", as Fluxer's own client writes it.
pub fn hello(can: &[Codec], conn: &str, sharing: bool) -> Vec<u8> {
    let opus =
        json!({"name": "opus", "type": "audio", "payload_type": 120, "priority": 1000, "encode": true, "decode": true});
    let all = [("AV1", 101, 5000), ("H265", 105, 4000), ("H264", 103, 3000), ("VP9", 109, 2000), ("VP8", 107, 1000)];
    let video = all.iter().map(|(name, no, priority)| {
        let decode = can.iter().any(|c| c.name().eq_ignore_ascii_case(name));
        json!({"name": name, "type": "video", "payload_type": no, "rtx_payload_type": no + 1, "priority": priority,
               "encode": sharing && *name=="VP8", "decode": decode})
    });
    let codecs: Vec<Value> = [opus].into_iter().chain(video).collect();
    let conn = Some(conn).filter(|c| !c.is_empty());
    let d = json!({"protocol": "livekit", "data": {"mode": "livekit-sfu"}, "codecs": codecs, "rtc_connection_id": conn, "experiments": []});
    let text = json!({"op": 1, "d": d}).to_string();
    Out::default().msg(2, Out::default().str(2, &text).str(4, TOPIC)).0
}

/// Who says hello in a message, if it is one.
pub fn greeting(message: &[u8]) -> Option<String> {
    let (mut who, mut text, mut topic) = (String::new(), vec![], String::new());
    for (n, v) in In(message) {
        match n {
            2 => {
                for (n, v) in v.msg() {
                    match n {
                        2 => text = v.bytes().to_vec(),
                        4 => topic = v.str(),
                        _ => {}
                    }
                }
            }
            4 => who = v.str(),
            _ => {}
        }
    }
    let op = |t: &[u8]| serde_json::from_slice::<Value>(t).ok()?.get("op")?.as_i64();
    (topic == TOPIC && op(&text) == Some(1)).then_some(who)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hello_is_understood() {
        let mut m = hello(&[Codec::Vp8], "abc", false);
        // The server adds who sent it.
        m.extend(Out::default().str(4, "user_5_x").0);
        assert_eq!(greeting(&m).as_deref(), Some("user_5_x"));
        for n in 0..m.len() {
            let _ = greeting(&m[..n]);
        }
        assert_eq!(greeting(&Out::default().msg(2, Out::default().str(2, "{\"op\":1}").str(4, "other")).0), None);
    }

    #[test]
    fn nonsense_is_no_hello() {
        use crate::voice::crypto::tests::noise;
        let wrap = |text: &str| Out::default().msg(2, Out::default().str(2, text).str(4, TOPIC)).str(4, "a").0;
        assert_eq!(greeting(&wrap("{\"op\": 1}")).as_deref(), Some("a"));
        // Fluxer's own other messages, wrong types, and more depth than anyone needs.
        let deep = format!("{{\"op\": 1, \"d\": {}", "[".repeat(100_000));
        for text in
            ["", "1", "[1]", "null", "{}", "{\"op\": 14}", "{\"op\": \"1\"}", "{\"op\": 1", "{\"op\": 1e99}", &deep]
        {
            assert_eq!(greeting(&wrap(text)), None, "{text:.40}");
        }
        let hello = hello(&Codec::ALL, "", false);
        for n in 0..3000 {
            greeting(&noise(n, n as usize % 200));
            let mut bad = hello.clone();
            bad[n as usize * 7 % hello.len()] ^= noise(n, 1)[0] | 1;
            greeting(&bad);
        }
    }
}
