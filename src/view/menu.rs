//! Keep reports and destructive actions together at the foot of a menu.
use crate::app::Act;

type Item = (String, Act);

pub(super) fn danger(a: &Act) -> bool {
    matches!(a, Act::Delete(_) | Act::AskDelete(_) | Act::Sure(..) | Act::Judge(crate::judge::Do::Open(..)))
}

pub(super) fn rows<'a>(items: &'a [Item], gap: &'a Item) -> Vec<&'a Item> {
    // Confirmation questions keep their own order, with Cancel second.
    if items.len() == 2 && matches!(items[1].1, Act::Close) {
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
