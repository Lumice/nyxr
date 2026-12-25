//! The lines Fluxer writes itself: joins, pins, calls, name changes and so on.

use crate::app::Data;
use crate::model::{iso_secs, unix_secs, Id, Message, User};
use crate::text::{Run, Span, BOLD};

/// What a word in such a line opens.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tap {
    Person(Id),
    /// A message in a channel.
    Message(Id, Id),
    Thread(Id),
    Pins,
}

/// Message types that are a system line. Type 99 is an ordinary message that
/// Fluxer's own account wrote.
pub fn is(kind: u8) -> bool {
    !matches!(kind, 0 | 19 | 99)
}

/// A flag on the end of a stage that ran out by itself.
const ENDED_ALONE: u32 = 1 << 24;

fn plain(text: impl Into<String>) -> Run {
    Run { text: text.into(), st: 0, span: None }
}

fn strong(text: impl Into<String>) -> Run {
    Run { text: text.into(), st: BOLD, span: None }
}

fn tap(text: impl Into<String>, to: Tap) -> Run {
    Run { text: text.into(), st: 0, span: Some(Span::Tap(to)) }
}

/// "1 hour and 5 minutes", rounded up to whole minutes as Fluxer does.
fn lasted(secs: i64) -> String {
    if secs < 60 {
        return "a few seconds".into();
    }
    let mut left = (secs + 59) / 60;
    let mut parts = Vec::new();
    for (name, size) in [("day", 1440), ("hour", 60), ("minute", 1)] {
        let n = left / size;
        left %= size;
        if n > 0 {
            parts.push(format!("{n} {name}{}", if n == 1 { "" } else { "s" }));
        }
    }
    match parts.as_slice() {
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        _ => format!("{}, {}, and {}", parts[0], parts[1], parts[2]),
    }
}

/// How the poll in a result message ended, after "has closed."
fn poll(m: &Message) -> (String, String) {
    let embed = m.embeds.iter().find(|e| e.kind == "poll_result");
    let field = |name: &str| embed.and_then(|e| e.fields.iter().find(|f| f.name == name)).map(|f| f.value.as_str());
    let num = |name: &str| field(name).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let total = num("total_votes");
    let result = match field("victor_answer_text") {
        _ if embed.is_none() => String::new(),
        Some(t) if total > 0 => {
            let share = (num("victor_answer_votes") * 100 + total / 2) / total;
            format!(" Winning answer: {t} ({share}%).")
        }
        _ if total > 0 => " The results were tied.".into(),
        _ => " There were no votes.".into(),
    };
    (field("poll_question_text").unwrap_or("").into(), result)
}

/// The sentence for a system message.
pub fn line(m: &Message, d: &Data, guild: Id) -> Vec<Run> {
    let person = |u: &User| {
        // Someone only named in this message is not in the list of people yet.
        let name = if d.users.contains_key(&u.id) { d.user_name(u.id, guild) } else { u.display().into() };
        Run { text: name, st: BOLD, span: Some(Span::Tap(Tap::Person(u.id))) }
    };
    let a = person(&m.author);
    let other = m.mentions.first();
    let to = m.message_reference.unwrap_or_default();
    let text = m.content.as_str();
    // " the stage Topic", or " the stage" without one.
    let stage = |mut before: Vec<Run>, after: &str| {
        if !text.is_empty() {
            before.extend([plain(" "), strong(text)]);
        }
        before.push(plain(after));
        before
    };
    match m.kind {
        1 => match other {
            Some(u) => vec![a, plain(" added "), person(u), plain(" to the group.")],
            None => vec![a, plain(" added someone to the group.")],
        },
        2 => match other {
            Some(u) if u.id == m.author.id => vec![a, plain(" has left the group.")],
            Some(u) => vec![a, plain(" removed "), person(u), plain(" from the group.")],
            None => vec![a, plain(" removed someone from the group.")],
        },
        3 => {
            let call = m.call.as_ref();
            let end = call.and_then(|c| iso_secs(c.ended_timestamp.as_deref()?));
            let Some(end) = end else { return vec![a, plain(" started a call.")] };
            let long = lasted(end - unix_secs(m.id));
            let was_there = m.author.id == d.me.id || call.is_some_and(|c| c.participants.contains(&d.me.id));
            if was_there {
                vec![a, plain(format!(" started a call that lasted {long}."))]
            } else {
                vec![plain("You missed a call from "), a, plain(format!(" that lasted {long}."))]
            }
        }
        4 if text.is_empty() => vec![a, plain(" changed the channel name.")],
        4 => vec![a, plain(" changed the channel name to "), strong(text), plain(".")],
        5 => vec![a, plain(" changed the channel icon.")],
        6 => vec![
            a,
            plain(" pinned "),
            if to.message_id != 0 {
                tap("a message", Tap::Message(m.channel_id, to.message_id))
            } else {
                plain("a message")
            },
            plain(" to this channel. See "),
            tap("all pinned messages", Tap::Pins),
            plain("."),
        ],
        7 => vec![a, plain(" joined the server.")],
        12 => vec![
            a,
            plain(" followed "),
            strong(if text.is_empty() { "a channel" } else { text }),
            plain(" into this channel. Messages published there will appear here."),
        ],
        18 => {
            let name = if text.is_empty() { "a thread" } else { text };
            let name = if to.channel_id != 0 { tap(name, Tap::Thread(to.channel_id)) } else { strong(name) };
            vec![a, plain(" started a thread: "), name]
        }
        21 => vec![plain("The message this thread started from was deleted.")],
        27 => stage(
            vec![a, plain(" started the stage")],
            if m.mention_everyone { " and mentioned everyone." } else { "." },
        ),
        28 if m.flags & ENDED_ALONE != 0 => stage(vec![plain("The stage")], " ended."),
        28 => stage(vec![a, plain(" ended the stage")], "."),
        29 => vec![a, plain(" is now on stage.")],
        30 => vec![a, plain(" raised a hand.")],
        31 => vec![a, plain(" changed the stage topic to "), strong(text), plain(".")],
        46 => {
            let (question, result) = poll(m);
            let mut line = vec![a, plain("'s poll "), strong(question), plain(format!(" has closed.{result}"))];
            if to.message_id != 0 {
                line.extend([plain(" "), tap("View poll", Tap::Message(m.channel_id, to.message_id))]);
            }
            line
        }
        _ => vec![plain("Update nyxr to view this message.")],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn say(json: &str) -> String {
        let m: Message = serde_json::from_str(json).unwrap();
        let mut d = Data::default();
        d.me.id = 1;
        line(&m, &d, 0).into_iter().map(|r| r.text).collect()
    }

    fn of(kind: u8, more: &str) -> String {
        say(&format!(r#"{{"id":"0","channel_id":"6","author":{{"id":"7","username":"Ada"}},"type":{kind}{more}}}"#))
    }

    #[test]
    fn every_system_type_is_a_sentence() {
        let bo = r#","mentions":[{"id":"8","username":"Bo"}]"#;
        let ada = r#","mentions":[{"id":"7","username":"Ada"}]"#;
        assert_eq!(of(1, bo), "Ada added Bo to the group.");
        assert_eq!(of(1, ""), "Ada added someone to the group.");
        assert_eq!(of(2, bo), "Ada removed Bo from the group.");
        assert_eq!(of(2, ada), "Ada has left the group.");
        assert_eq!(of(4, r#","content":"den""#), "Ada changed the channel name to den.");
        assert_eq!(of(5, ""), "Ada changed the channel icon.");
        assert_eq!(of(6, ""), "Ada pinned a message to this channel. See all pinned messages.");
        assert_eq!(of(7, ""), "Ada joined the server.");
        assert_eq!(
            of(12, r##","content":"News #updates""##),
            "Ada followed News #updates into this channel. Messages published there will appear here."
        );
        assert_eq!(of(18, r#","content":"Parts""#), "Ada started a thread: Parts");
        assert_eq!(of(21, ""), "The message this thread started from was deleted.");
        assert_eq!(
            of(27, r#","content":"Q&A","mention_everyone":true"#),
            "Ada started the stage Q&A and mentioned everyone."
        );
        assert_eq!(of(27, ""), "Ada started the stage.");
        assert_eq!(of(28, r#","content":"Q&A""#), "Ada ended the stage Q&A.");
        assert_eq!(of(28, r#","flags":16777216"#), "The stage ended.");
        assert_eq!(of(29, ""), "Ada is now on stage.");
        assert_eq!(of(30, ""), "Ada raised a hand.");
        assert_eq!(of(31, r#","content":"Rust""#), "Ada changed the stage topic to Rust.");
        assert_eq!(of(77, r#","content":"raw""#), "Update nyxr to view this message.");
        assert!(!is(0) && !is(19) && !is(99) && is(7));
    }

    #[test]
    fn calls_and_polls_say_how_they_ended() {
        assert_eq!(of(3, ""), "Ada started a call.");
        // ID 0 is the start of Fluxer's clock, 2015.
        let call =
            |who: &str, end: &str| of(3, &format!(r#","call":{{"participants":[{who}],"ended_timestamp":"{end}"}}"#));
        assert_eq!(call(r#""1""#, "2015-01-01T01:04:01.000Z"), "Ada started a call that lasted 1 hour and 5 minutes.");
        assert_eq!(call(r#""7""#, "2015-01-01T00:00:20.000Z"), "You missed a call from Ada that lasted a few seconds.");
        assert_eq!(lasted(2 * 86400 + 3600 + 60), "2 days, 1 hour, and 1 minute");
        let result = |fields: &str| of(46, &format!(r#","embeds":[{{"type":"poll_result","fields":[{fields}]}}]"#));
        let q = r#"{"name":"poll_question_text","value":"Lunch?"},{"name":"total_votes","value":"3"}"#;
        assert_eq!(
            result(&format!(
                r#"{q},{{"name":"victor_answer_text","value":"Soup"}},{{"name":"victor_answer_votes","value":"2"}}"#
            )),
            "Ada's poll Lunch? has closed. Winning answer: Soup (67%)."
        );
        assert_eq!(result(q), "Ada's poll Lunch? has closed. The results were tied.");
    }
}
