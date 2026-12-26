//! Keep reports and destructive actions together at the foot of a menu.
use crate::app::Act;

type Item = (String, Act);

pub(super) fn danger(a: &Act) -> bool {
    matches!(
        a,
        Act::Delete(_)
            | Act::AskDelete(_)
            | Act::Group(crate::group::Do::Leave(..))
            | Act::Sure(..)
            | Act::Judge(crate::judge::Do::Open(..))
    )
}

pub(super) fn rows<'a>(items: &'a [Item], gap: &'a Item) -> Vec<&'a Item> {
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
