//! Colours for code blocks: comments, strings, numbers and keywords. It knows
//! how each family of languages writes those and nothing more.

mod chat;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tint {
    Keyword,
    Str,
    Number,
    Comment,
}

struct Lang {
    /// Words separated by spaces.
    words: &'static str,
    line: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    quotes: &'static [&'static str],
    /// Keywords are written in any case, as in SQL.
    any_case: bool,
}

const C_LIKE: Lang =
    Lang { words: "", line: &["//"], block: Some(("/*", "*/")), quotes: &["\"", "'"], any_case: false };
const HASH: Lang = Lang { words: "", line: &["#"], block: None, quotes: &["\"", "'"], any_case: false };

/// Longer marks come first, so that `"""` is not read as `""` and `"`.
fn lang(name: &str) -> Option<Lang> {
    Some(match name {
        "rust" | "rs" => Lang {
            words: "as async await break const continue crate dyn else enum extern false fn for if impl in let loop \
                    match mod move mut pub ref return self Self static struct super trait true type unsafe use where \
                    while bool char str u8 u16 u32 u64 usize i8 i16 i32 i64 isize f32 f64 String Vec Option Result \
                    Some None Ok Err",
            ..C_LIKE
        },
        "js" | "javascript" | "jsx" | "ts" | "typescript" | "tsx" | "mjs" | "cjs" | "mts" | "cts" => Lang {
            words: "abstract as async await break case catch class const continue debugger default delete do else \
                    enum export extends false finally for from function get if implements import in instanceof \
                    interface let new null of private protected public readonly return set static super switch this \
                    throw true try type typeof undefined var void while with yield any boolean number string",
            quotes: &["\"", "'", "`"],
            ..C_LIKE
        },
        "c" | "h" | "cpp" | "c++" | "cc" | "hpp" | "cxx" => Lang {
            words: "auto bool break case catch char class const constexpr continue default delete do double else \
                    enum explicit extern false float for friend goto if inline int long namespace new noexcept \
                    nullptr operator private protected public return short signed sizeof static struct switch \
                    template this throw true try typedef typename union unsigned using virtual void volatile while \
                    #include #define #if #ifdef #ifndef #endif #else #pragma size_t uint8_t uint32_t uint64_t",
            ..C_LIKE
        },
        "java" | "kotlin" | "kt" | "cs" | "csharp" | "c#" | "swift" | "dart" | "scala" => Lang {
            words: "abstract as async await base bool boolean break byte case catch char class const continue data \
                    default defer do double else enum extends extension false final finally float for foreach fun \
                    func guard if implements import in int interface internal is let long namespace new nil null \
                    object out override package private protected protocol public readonly record return sealed \
                    short static string struct super switch this throw throws true try using val var virtual void \
                    volatile when where while yield",
            ..C_LIKE
        },
        "go" | "golang" => Lang {
            words: "break case chan const continue default defer else fallthrough false for func go goto if import \
                    interface map nil package range return select struct switch true type var bool byte error \
                    float64 int int64 rune string uint",
            quotes: &["\"", "'", "`"],
            ..C_LIKE
        },
        "php" => Lang {
            words: "abstract and array as break case catch class clone const continue declare default do echo else \
                    elseif extends false final finally fn for foreach function global if implements include \
                    instanceof interface match namespace new null or private protected public require return static \
                    switch this throw trait true try use var while yield",
            line: &["//", "#"],
            ..C_LIKE
        },
        "python" | "py" | "python3" | "py3" => Lang {
            words: "and as assert async await break class continue def del elif else except False finally for from \
                    global if import in is lambda match None nonlocal not or pass raise return self True try while \
                    with yield",
            quotes: &["\"\"\"", "'''", "\"", "'"],
            ..HASH
        },
        "ruby" | "rb" => Lang {
            words: "alias and begin break case class def defined do else elsif end ensure false for if in module \
                    next nil not or redo require rescue retry return self super then true undef unless until when \
                    while yield",
            ..HASH
        },
        "sh" | "bash" | "shell" | "zsh" | "fish" | "console" | "shellsession" => Lang {
            words: "case cd do done elif else esac exit export fi for function if in local read return set shift \
                    source sudo then trap unset until while begin end switch and or not",
            ..HASH
        },
        "toml" | "yaml" | "yml" | "ini" | "conf" | "dockerfile" | "makefile" | "make" | "nix" => Lang {
            words: "true false null yes no on off FROM RUN COPY ENV WORKDIR CMD ENTRYPOINT EXPOSE ARG",
            quotes: &["\"\"\"", "\"", "'"],
            ..HASH
        },
        "json" | "json5" | "jsonc" => Lang { words: "true false null", quotes: &["\""], ..C_LIKE },
        "css" | "scss" | "less" => Lang { words: "important and not from to", line: &[], ..C_LIKE },
        "sql" => Lang {
            words: "add all alter and as asc begin between by case column commit constraint create cross delete desc \
                    distinct drop else end exists foreign from full group having in index inner insert int into is \
                    join key left like limit not null offset on or order outer primary references right rollback \
                    select set table text then union unique update values varchar view when where with",
            line: &["--"],
            quotes: &["'", "\""],
            any_case: true,
            ..C_LIKE
        },
        "lua" => Lang {
            words: "and break do else elseif end false for function goto if in local nil not or repeat return then \
                    true until while",
            line: &["--"],
            block: Some(("--[[", "]]")),
            ..C_LIKE
        },
        "html" | "xml" | "svg" | "vue" | "svelte" => {
            Lang { words: "", line: &[], block: Some(("<!--", "-->")), quotes: &["\""], any_case: false }
        }
        _ => return chat::language(name),
    })
}

/// The stretches of `code` to tint, in order, as byte ranges.
pub fn tint(name: &str, code: &str) -> Vec<(std::ops::Range<usize>, Tint)> {
    let mut out = Vec::new();
    // Very long blocks stay plain rather than become thousands of pieces.
    if code.len() > 16 << 10 || name.len() > 32 {
        return out;
    }
    let lower = name.to_ascii_lowercase();
    let name = lower.as_str();
    if matches!(name, "diff" | "patch") {
        return chat::diff(code);
    }
    let Some(l) = lang(name) else { return out };
    let powershell = matches!(name, "ps1" | "powershell" | "pwsh");
    let batch = matches!(name, "bat" | "batch" | "cmd");
    let word = |c: char| c.is_alphanumeric() || c == '_' || powershell && c == '-';
    let mut i = 0;
    while i < code.len() {
        let rest = &code[i..];
        // Block comments go first: Lua's begins like its line comment.
        if let Some((open, close)) = l.block.filter(|(open, _)| rest.starts_with(open)) {
            let end = rest[open.len()..].find(close).map_or(rest.len(), |n| open.len() + n + close.len());
            out.push((i..i + end, Tint::Comment));
            i += end;
            continue;
        }
        let before = code[..i].chars().next_back();
        // `#` inside a word, as in `$#` or `a#b`, starts nothing.
        let comment = l
            .line
            .iter()
            .any(|m| rest.starts_with(m) && (*m != "#" || before.is_none_or(|c| c.is_whitespace() || c == ';')));
        let rem = batch
            && rest.get(..3).is_some_and(|s| s.eq_ignore_ascii_case("rem"))
            && rest[3..].starts_with(char::is_whitespace)
            && before.is_none_or(char::is_whitespace);
        if comment || rem {
            let end = rest.find('\n').unwrap_or(rest.len());
            out.push((i..i + end, Tint::Comment));
            i += end;
            continue;
        }
        if let Some(q) = l.quotes.iter().find(|q| rest.starts_with(*q)) {
            if let Some(end) = string_end(rest, q, name) {
                out.push((i..i + end, Tint::Str));
                i += end;
                continue;
            }
        }
        let c = rest.chars().next().unwrap_or(' ');
        let marked = c == '#' && rest[1..].starts_with(|c: char| c.is_alphabetic());
        if word(c) || marked {
            let end = rest[c.len_utf8()..].find(|c| !word(c)).map_or(rest.len(), |n| n + c.len_utf8());
            let w = &rest[..end];
            let known = l.words.split_whitespace().any(|k| if l.any_case { k.eq_ignore_ascii_case(w) } else { k == w });
            if known {
                out.push((i..i + end, Tint::Keyword));
            } else if c.is_ascii_digit() {
                // With its fraction, if it has one.
                let frac = rest[end..].strip_prefix('.').filter(|t| t.starts_with(|c: char| c.is_ascii_digit()));
                let end = frac.map_or(end, |t| end + 1 + t.find(|c| !word(c)).unwrap_or(t.len()));
                out.push((i..i + end, Tint::Number));
                i += end;
                continue;
            }
            i += end;
            continue;
        }
        i += c.len_utf8();
    }
    out
}

/// Where the string that starts `rest` ends, if it does as a string would.
fn string_end(rest: &str, q: &str, lang: &str) -> Option<usize> {
    let many_lines = q.len() == 3 || q == "`" || matches!(lang, "rust" | "rs" | "sh" | "bash" | "sql");
    // In Rust a lone ' is a lifetime, unless a single character follows.
    if q == "'" && matches!(lang, "rust" | "rs") {
        let mut c = rest[1..].chars();
        if c.next() != Some('\\') && c.next() != Some('\'') {
            return None;
        }
    }
    let mut chars = rest[q.len()..].char_indices();
    while let Some((n, c)) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if rest[q.len() + n..].starts_with(q) {
            return Some(q.len() + n + q.len());
        } else if c == '\n' && !many_lines {
            return None;
        }
    }
    // Cut off in the middle: still a string where one may span lines.
    many_lines.then_some(rest.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(lang: &str, code: &str) -> String {
        let t = tint(lang, code);
        t.into_iter().map(|(r, k)| format!("{k:?}({})", &code[r])).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn each_family_is_read_its_own_way() {
        assert_eq!(
            show("rust", "let a: &'a str = \"x\\\"y\"; // 'no'"),
            "Keyword(let) Keyword(str) Str(\"x\\\"y\") Comment(// 'no')"
        );
        assert_eq!(show("rs", "'x' 1.5 x2 0xff"), "Str('x') Number(1.5) Number(0xff)");
        assert_eq!(show("py", "def f(): # no\n  '''a\nb'''"), "Keyword(def) Comment(# no) Str('''a\nb''')");
        assert_eq!(show("sh", "echo $# 'a' # b"), "Str('a') Comment(# b)");
        assert_eq!(show("SQL", "SELECT 1 -- x"), "Keyword(SELECT) Number(1) Comment(-- x)");
        assert_eq!(show("lua", "--[[ a\nb ]] local"), "Comment(--[[ a\nb ]]) Keyword(local)");
        assert_eq!(show("js", "`a\nb` /* c"), "Str(`a\nb`) Comment(/* c)");
        assert_eq!(show("c", "#include <a.h>"), "Keyword(#include)");
    }

    #[test]
    fn chat_languages_and_patches() {
        assert_eq!(show("diff", "@@ title\n-old\n+new\n+more"), "Keyword(@@ title\n) Number(-old\n) Str(+new\n+more)");
        assert_eq!(show("PS1", "Write-Host 'ok' # done"), "Keyword(Write-Host) Str('ok') Comment(# done)");
        assert_eq!(show("cmd", "REM echo off"), "Comment(REM echo off)");
        assert_eq!(show("haskell", "where -- text"), "Keyword(where) Comment(-- text)");
        for (alias, word) in [
            ("zig", "comptime"),
            ("gql", "query"),
            ("asm", "MOV"),
            ("elixir", "defmodule"),
            ("r", "function"),
            ("pl", "print"),
            ("glsl", "#version"),
            ("cmake", "add_library"),
            ("py3", "def"),
        ] {
            assert_eq!(show(alias, word), format!("Keyword({word})"));
        }
        assert!(tint("patch", &"+line\n".repeat(3000)).is_empty());
        assert!(tint("powershell", &"return ".repeat(3000)).is_empty());
    }

    #[test]
    fn unknown_languages_and_odd_text_stay_plain() {
        assert_eq!(show("brainfuck", "let x"), "");
        assert_eq!(show("", "let x"), "");
        assert_eq!(show("js", "it's é 漢字"), "");
        assert_eq!(show("json", "\"é\": null"), "Str(\"é\") Keyword(null)");
    }
}
