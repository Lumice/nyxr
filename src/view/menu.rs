//! Keep reports and destructive actions together at the foot of a menu.
use crate::app::Act;
use crate::icons::{Glyph, Sign};

type Item = (String, Act);

/// What can't be undone.
pub(crate) fn danger(a: &Act) -> bool {
    matches!(
        a,
        Act::Delete(_)
            | Act::AskDelete(_)
            | Act::AskUnFav(_)
            | Act::UnFav(_)
            | Act::Group(crate::group::Do::Leave(..))
            | Act::Sure(..)
            | Act::Erase(..)
            | Act::Judge(crate::judge::Do::Open(..))
    )
}

/// Drawn in red.
pub(super) fn red(label: &str, a: &Act) -> bool {
    danger(a) || matches!(a, Act::Report(_)) || matches!(label, "Remove reactions" | "Remove this reaction")
}

/// Marks a menu whose entries already stand where they belong.
const ARRANGED: &str = "arranged";

pub(crate) fn arranged(mut items: Vec<Item>) -> Vec<Item> {
    items.insert(0, (ARRANGED.into(), Act::Block));
    items
}

/// Puts what a link offers above the entries about the text of a message.
pub(crate) fn add_link(items: &mut Vec<Item>, url: String, open: Act) {
    let own = [("Copy link".to_string(), Act::CopyText(url)), ("Open link".to_string(), open), crate::admin::gap()];
    let unread = items.iter().position(|i| matches!(i.1, Act::MarkUnread(_))).unwrap_or(0);
    let at = items[..unread].iter().rposition(|i| matches!(i.1, Act::Block)).map_or(0, |i| i + 1);
    items.splice(at..at, own);
}

/// The drawing beside an entry. Requests only differ in their words.
pub(super) fn glyph(label: &str, a: &Act) -> Option<Sign> {
    use crate::express::Do as Express;
    use Glyph::*;
    let menu = |g| Some(Sign::Menu(g));
    match a {
        Act::More(_) | Act::PersonMenu(..) => return menu(Right),
        Act::Picker(..) | Act::Express(Express::Who(..)) => return Some(Sign::React),
        Act::Reply(_) => return Some(Sign::Reply),
        Act::Gif(_) | Act::Fav(_) => return Some(Sign::Send),
        Act::Threads(..) => return Some(Sign::Threads),
        Act::Pins => return Some(Sign::Pins),
        Act::People => return Some(Sign::People),
        Act::Inbox(_) => return Some(Sign::Inbox),
        Act::Forward(_) => return Some(Sign::Forward),
        Act::Edit(_) => return menu(Pencil),
        Act::AskDelete(_) | Act::Delete(_) => return Some(Sign::Delete),
        Act::AskUnFav(_) | Act::UnFav(_) => return Some(Sign::Delete),
        Act::MarkRead(_) | Act::MarkGuild(_) | Act::MarkCategory(_) => return menu(Eye),
        Act::MarkUnread(_) => return menu(Envelope),
        Act::Tab(_) => return menu(Tabs),
        Act::FavChan(_) | Act::Keep(_) | Act::FavGif(_) => return Some(Sign::Favourites),
        Act::FullProfile(_) => return menu(Person),
        Act::Message(_) => return Some(Sign::Messages),
        Act::EditNote(_) => return Some(Sign::Notes),
        Act::Silence(..) => return menu(BellOff),
        Act::Levels(_) | Act::BadgeMenu(..) | Act::ServerAlerts(_) | Act::Notify(..) => return Some(Sign::Follow),
        Act::Report(_) => return menu(Flag),
        Act::Mod(_) => return Some(Sign::Mods),
        Act::Save(..) => return menu(Download),
        Act::CopyPicture(_) => return Some(Sign::CopyCode),
        Act::Invite(_) | Act::Group(crate::group::Do::Pick(_)) => return menu(PersonAdd),
        Act::Group(crate::group::Do::Leave(..)) => return menu(Door),
        Act::Call(_) | Act::Join(_) => return Some(Sign::Call),
        Act::Leave => return Some(Sign::Leave),
        Act::Collapse(_) | Act::CollapseAll(..) => return menu(Fold),
        _ => {}
    }
    let starts = |v: &[&str]| v.iter().any(|s| label.starts_with(s));
    if let Act::Bookmark(_) = a {
        return menu(if starts(&["Remove"]) { Bookmarked } else { Bookmark });
    }
    if let Act::Translate(_) | Act::Untranslate(_) = a {
        return Some(Sign::Translate);
    }
    if let Act::CopyText(_) = a {
        return if label.ends_with(" ID") {
            menu(Number)
        } else if label.ends_with("link") || label.ends_with("URL") {
            Some(Sign::Link)
        } else {
            Some(Sign::CopyCode)
        };
    }
    let table: &[(&[&str], Sign)] = &[
        (&["Pin ", "Unpin "], Sign::Pins),
        (&["Favourite ", "Remove this sticker"], Sign::Favourites),
        (&["Publish", "Follow announcements"], Sign::Announcement),
        (&["Open in Google"], Sign::Menu(Translate)),
        (&["Reverse image"], Sign::Search),
        (&["Open link", "Open emoji", "Open sticker", "Open in another"], Sign::Menu(Outside)),
        (&["Hide link previews", "Show link previews"], Sign::Menu(Unlink)),
        (&["Create thread", "Open thread"], Sign::Threads),
        (&["End poll"], Sign::Menu(Bars)),
        (&["Jump to date"], Sign::Menu(Calendar)),
        (&["Select messages"], Sign::Menu(Picked)),
        (&["Mute ", "Unmute "], Sign::Menu(BellOff)),
        (&["Hide muted", "Show muted"], Sign::Menu(Eye)),
        (&["Notif", "Notify"], Sign::Follow),
        (&["Remove friend"], Sign::Menu(PersonRemove)),
        (&["Add friend", "Accept friend"], Sign::Menu(PersonAdd)),
        (&["Block", "Unblock"], Sign::Menu(Block)),
        (&["Time out", "End timeout", "Slow mode", "Close after"], Sign::Menu(Clock)),
        (&["Kick", "Take out"], Sign::Menu(Boot)),
        (&["Ban"], Sign::Menu(Gavel)),
        (&["Delete"], Sign::Delete),
        (&["Leave", "Close "], Sign::Menu(Door)),
        (&["Remove"], Sign::Stop),
        (&["Unlock", "Open "], Sign::Menu(Opened)),
        (&["Lock", "Permissions"], Sign::Menu(Padlock)),
        (&["Tags", "Edit tags"], Sign::Menu(Tag)),
        (&["Follow"], Sign::Follow),
        (&["Create channel", "Create category"], Sign::Menu(NewChannel)),
        (&["Duplicate"], Sign::CopyText),
        (&["Roles", "Choose your roles"], Sign::Mods),
        (&["Server info", "Server settings", "Channel settings", "Category settings"], Sign::Settings),
        (&["Webhooks"], Sign::Menu(Hook)),
        (&["Move up"], Sign::Menu(Up)),
        (&["Move down"], Sign::Menu(Down)),
        (&["Rename", "Change ", "Edit ", "Friend nickname"], Sign::Menu(Pencil)),
    ];
    table.iter().find(|(words, _)| starts(words)).map(|t| t.1)
}

/// Without lines at the ends, or two in a row.
fn tidy<'a>(items: &'a [Item], gap: &'a Item) -> Vec<&'a Item> {
    let mut rows: Vec<&Item> = Vec::with_capacity(items.len());
    let line = |i: &Item| i.0.is_empty() && matches!(i.1, Act::Block);
    for item in items {
        if !line(item) {
            rows.push(item);
        } else if rows.last().is_some_and(|i| !line(i)) {
            rows.push(gap);
        }
    }
    if rows.last().is_some_and(|i| line(i)) {
        rows.pop();
    }
    rows
}

pub(super) fn rows<'a>(items: &'a [Item], gap: &'a Item) -> Vec<&'a Item> {
    if let Some((mark, Act::Block)) = items.first() {
        if mark == ARRANGED {
            return tidy(&items[1..], gap);
        }
    }
    // Confirmation questions keep their options first and Cancel last.
    if matches!(items.last(), Some((_, Act::Close))) {
        return items.iter().collect();
    }
    let ordinary = items.iter().filter(|i| !danger(&i.1) && !matches!(i.1, Act::Report(_)));
    let reports = items.iter().filter(|i| matches!(i.1, Act::Report(_)));
    let last = items.iter().filter(|i| danger(&i.1));
    let mut rows = Vec::with_capacity(items.len() + 1);
    let mut separate = false;
    for item in ordinary.chain([gap]).chain(reports).chain(last) {
        if item.0.is_empty() && matches!(item.1, Act::Block) {
            separate = !rows.is_empty();
        } else {
            if separate {
                rows.push(gap);
                separate = false;
            }
            rows.push(item);
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admin::{gap, req, sure};
    use crate::group::Do;

    #[test]
    fn an_arranged_menu_keeps_its_order_and_loses_loose_lines() {
        let entry = |s: &str, a| (s.to_string(), a);
        let items = arranged(vec![
            gap(),
            entry("Delete message", Act::AskDelete(1)),
            gap(),
            gap(),
            entry("Copy message ID", Act::CopyText("1".into())),
            gap(),
        ]);
        let line = gap();
        let labels: Vec<&str> = rows(&items, &line).iter().map(|i| i.0.as_str()).collect();
        assert_eq!(labels, ["Delete message", "", "Copy message ID"]);
    }

    #[test]
    fn a_link_stands_above_the_text_of_its_message() {
        let entry = |s: &str, a| (s.to_string(), a);
        let mut items = arranged(vec![
            entry("Reply", Act::Reply(1)),
            gap(),
            entry("Copy text", Act::CopyText("a".into())),
            entry("Mark as unread", Act::MarkUnread(1)),
        ]);
        add_link(&mut items, "https://a.example".into(), Act::Row);
        let line = gap();
        let labels: Vec<&str> = rows(&items, &line).iter().map(|i| i.0.as_str()).collect();
        assert_eq!(labels, ["Reply", "", "Copy link", "Open link", "", "Copy text", "Mark as unread"]);
    }

    #[test]
    fn leave_group_follows_copy_but_its_options_stay_above_the_question() {
        let leave = ("Leave group".into(), Act::Group(Do::Leave(1, false, false)));
        let copy = ("Copy ID".into(), Act::CopyText("1".into()));
        let items = [leave.clone(), copy];
        assert!(matches!(rows(&items, &gap()).last().unwrap().1, Act::Group(Do::Leave(..))));

        let confirm = sure("Delete messages".into(), req("DELETE", "/channels/1".into(), serde_json::Value::Null, ""));
        let choices = [leave, gap(), ("Leave".into(), confirm), ("Cancel".into(), Act::Close)];
        let line = gap();
        let ordered = rows(&choices, &line);
        assert!(matches!(ordered[0].1, Act::Group(Do::Leave(..))));
        assert!(matches!(ordered[2].1, Act::Sure(..)));
        assert!(matches!(ordered[3].1, Act::Close));
    }
}
