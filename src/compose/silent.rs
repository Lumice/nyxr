//! Fluxer removes the leading @silent and suppresses push and desktop notifications.
pub const SUPPRESS_NOTIFICATIONS: u64 = 1 << 12;

pub fn silent_content(text: &str) -> Option<&str> {
    let rest = text.trim_start().strip_prefix("@silent")?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| rest.trim_start())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writing_silent_is_a_separate_word_at_the_start() {
        assert_eq!(silent_content(" @silent\nquiet"), Some("quiet"));
        assert_eq!(silent_content("@silent"), Some(""));
        for s in ["hello @silent", "@silentfox", "@Silent hi", "@silent!"] {
            assert_eq!(silent_content(s), None);
        }
    }
}
