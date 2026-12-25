//! A port of CPython 3.11 `textwrap.wrap` for the options the menu uses: `break_long_words=True`,
//! `break_on_hyphens=True`, `drop_whitespace=True`, no indents, no `max_lines`.
//!
//! Lengths are counted in code points (Python `len`), not display width. The text is split into
//! chunks with the same rules as `TextWrapper.wordsep_re` (runs of ASCII whitespace, words, words
//! split after a hyphen between letters, `--` em-dashes), then packed greedily. A chunk longer
//! than the width is split to fill the current line, preferring to break after a hyphen.
//!
//! # Differences from the Python version
//! - Character classes follow Python's `re` Unicode rules closely but not exactly: `\w` is
//!   approximated by `char::is_alphanumeric() || '_'` and a "letter" (`[^\d\W]`) by a `\w` char
//!   that is not `char::is_numeric()`. They differ only for rare numeric symbols (superscripts,
//!   Roman numerals), which never occur in menu labels.
//! - Width 0 is treated as 1 instead of raising `ValueError` (the menu never passes less than 1).

/// Python's `textwrap._whitespace`: the only characters chunking treats as spaces.
const ASCII_WS: [char; 6] = ['\t', '\n', '\x0b', '\x0c', '\r', ' '];

fn is_ws(c: char) -> bool {
    ASCII_WS.contains(&c)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_letter(c: char) -> bool {
    is_word(c) && !c.is_numeric()
}

fn is_word_punct(c: char) -> bool {
    is_word(c) || "!\"'&.,?".contains(c)
}

/// `chunk.strip() == ''` in Python.
fn is_blank(chunk: &[char]) -> bool {
    chunk.iter().all(|c| c.is_whitespace())
}

/// `-{2,}(?=\w)` at `p`: the end of the hyphen run if it matches.
fn em_dash_end(t: &[char], p: usize) -> Option<usize> {
    let run = t[p..].iter().take_while(|&&c| c == '-').count();
    (run >= 2 && t.get(p + run).is_some_and(|&c| is_word(c))).then_some(p + run)
}

/// End of the word chunk starting at `p` (third alternative of `wordsep_re`, lazy `\S+?`).
fn word_end(t: &[char], p: usize) -> usize {
    let n = t.len();
    let letter_at = |i: usize| t.get(i).is_some_and(|&c| is_letter(c));
    let mut e = p + 1;
    loop {
        // Hyphenated word: -(?: (?<=lt{2}-) | (?<=lt-lt-)) (?= lt -? lt)
        if e < n && t[e] == '-' {
            let behind = (e >= 2 && letter_at(e - 1) && letter_at(e - 2))
                || (e >= 3 && letter_at(e - 1) && t[e - 2] == '-' && letter_at(e - 3));
            let ahead = letter_at(e + 1) && (letter_at(e + 2) || (t.get(e + 2) == Some(&'-') && letter_at(e + 3)));
            if behind && ahead {
                return e + 1;
            }
        }
        // End of word: (?=ws|\Z)
        if e == n || is_ws(t[e]) {
            return e;
        }
        // Em-dash follows: (?<=wp) (?=-{2,}\w)
        if is_word_punct(t[e - 1]) && em_dash_end(t, e).is_some() {
            return e;
        }
        e += 1;
    }
}

/// `TextWrapper._split`: the chunk list `wordsep_re.split` produces (no empty chunks).
fn split_chunks(t: &[char]) -> Vec<Vec<char>> {
    let mut chunks = Vec::new();
    let mut p = 0;
    while p < t.len() {
        let end = if is_ws(t[p]) {
            p + t[p..].iter().take_while(|&&c| is_ws(c)).count()
        } else if let Some(e) = (p > 0 && t[p] == '-' && is_word_punct(t[p - 1])).then(|| em_dash_end(t, p)).flatten() {
            e
        } else {
            word_end(t, p)
        };
        chunks.push(t[p..end].to_vec());
        p = end;
    }
    chunks
}

/// `str.expandtabs(8)`.
fn expand_tabs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut col = 0usize;
    for c in text.chars() {
        match c {
            '\t' => {
                let n = 8 - col % 8;
                out.extend(std::iter::repeat_n(' ', n));
                col += n;
            }
            '\n' | '\r' => {
                out.push(c);
                col = 0;
            }
            _ => {
                out.push(c);
                col += 1;
            }
        }
    }
    out
}

/// `TextWrapper._handle_long_word` with `break_long_words` and `break_on_hyphens` on.
fn handle_long_word(rev_chunks: &mut [Vec<char>], cur_line: &mut Vec<Vec<char>>, cur_len: usize, width: usize) {
    let space_left = if width < 1 { 1 } else { width.saturating_sub(cur_len) };
    let chunk = rev_chunks.last_mut().expect("caller checked");
    let mut end = space_left;
    if chunk.len() > space_left {
        if let Some(h) = chunk[..space_left].iter().rposition(|&c| c == '-') {
            if h > 0 && chunk[..h].iter().any(|&c| c != '-') {
                end = h + 1;
            }
        }
    }
    let end = end.min(chunk.len());
    cur_line.push(chunk[..end].to_vec());
    chunk.drain(..end);
}

/// `textwrap.wrap(text, width, break_long_words=True, break_on_hyphens=True,
/// expand_tabs=expand_tabs, replace_whitespace=replace_whitespace)`.
///
/// Returns no lines for empty or all-whitespace text. `width` 0 is treated as 1 (Python raises).
pub fn wrap(text: &str, width: usize, expand_tabs_: bool, replace_whitespace: bool) -> Vec<String> {
    let width = width.max(1);
    let mut text = if expand_tabs_ { expand_tabs(text) } else { text.to_string() };
    if replace_whitespace {
        text = text.chars().map(|c| if is_ws(c) { ' ' } else { c }).collect();
    }
    let t: Vec<char> = text.chars().collect();
    let mut chunks = split_chunks(&t);
    chunks.reverse();

    let mut lines: Vec<String> = Vec::new();
    while !chunks.is_empty() {
        let mut cur_line: Vec<Vec<char>> = Vec::new();
        let mut cur_len = 0usize;
        // A whitespace chunk at the start of a line is dropped, except at the very beginning.
        if !lines.is_empty() && chunks.last().is_some_and(|c| is_blank(c)) {
            chunks.pop();
        }
        while let Some(c) = chunks.last() {
            if cur_len + c.len() <= width {
                cur_len += c.len();
                cur_line.push(chunks.pop().expect("non-empty"));
            } else {
                break;
            }
        }
        if chunks.last().is_some_and(|c| c.len() > width) {
            handle_long_word(&mut chunks, &mut cur_line, cur_len, width);
        }
        if cur_line.last().is_some_and(|c| is_blank(c)) {
            cur_line.pop();
        }
        if !cur_line.is_empty() {
            lines.push(cur_line.concat().into_iter().collect());
        }
    }
    lines
}

/// Python `str.splitlines()` (no `keepends`).
pub fn split_lines(text: &str) -> Vec<&str> {
    let is_break = |c: char| {
        matches!(c, '\n' | '\r' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}')
    };
    let mut out = Vec::new();
    let mut start = 0;
    let mut iter = text.char_indices().peekable();
    while let Some((i, c)) = iter.next() {
        if is_break(c) {
            out.push(&text[start..i]);
            let mut next = i + c.len_utf8();
            if c == '\r' {
                if let Some(&(j, '\n')) = iter.peek() {
                    iter.next();
                    next = j + 1;
                }
            }
            start = next;
        }
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// Python `str.center(width)` (CPython's padding split: the extra space goes right unless both
/// the margin and the width are odd).
pub fn py_center(s: &str, width: usize) -> String {
    let len = s.chars().count();
    if len >= width {
        return s.to_string();
    }
    let marg = width - len;
    let left = marg / 2 + (marg & width & 1);
    format!("{}{}{}", " ".repeat(left), s, " ".repeat(marg - left))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (text, width, expected) for the menu draw pass (`replace_whitespace=False, expand_tabs=False`).
    /// Expected values were produced by CPython 3.11 `textwrap.wrap`.
    #[allow(clippy::type_complexity)]
    const DRAW_CASES: &[(&str, usize, &[&str])] = &[
        ("RESUME", 28, &["RESUME"]),
        ("", 28, &[]),
        ("   ", 28, &[]),
        ("QUIT TO DESKTOP", 5, &["QUIT", "TO DE", "SKTOP"]),
        ("НАЛАШТУВАННЯ БОЙОВОГО ШІТПОСТИНГУ", 28, &["НАЛАШТУВАННЯ БОЙОВОГО", "ШІТПОСТИНГУ"]),
        ("НАЛАШТУВАННЯ СІЛЬСЬКОГО WI-FI", 28, &["НАЛАШТУВАННЯ СІЛЬСЬКОГО WI-", "FI"]),
        ("ЗБЕРЕГТИ ФОРМУ 12-Б", 10, &["ЗБЕРЕГТИ", "ФОРМУ 12-Б"]),
        ("well-known self-evident truth", 12, &["well-known", "self-evident", "truth"]),
        ("well-known self-evident truth", 7, &["well-", "known", "self-", "evident", "truth"]),
        ("a-b-c-d-e-f-g-h", 4, &["a-b-", "c-d-", "e-f-", "g-h"]),
        ("foo--bar baz", 5, &["foo--", "bar", "baz"]),
        ("foo--bar baz", 4, &["foo", "--", "bar", "baz"]),
        ("  leading space kept", 10, &["  leading", "space kept"]),
        ("trailing spaces   ", 8, &["trailing", "spaces"]),
        ("supercalifragilistic", 6, &["superc", "alifra", "gilist", "ic"]),
        ("ab-cdefghijklmnop", 6, &["ab-cde", "fghijk", "lmnop"]),
        ("abc-defghijklmnop", 6, &["abc-de", "fghijk", "lmnop"]),
        ("x  y", 1, &["x", "y"]),
        ("15 СЕРПНЯ — ДЕНЬ АРХЕОЛОГА УКРАЇНИ", 28, &["15 СЕРПНЯ — ДЕНЬ АРХЕОЛОГА", "УКРАЇНИ"]),
        ("ДЕНЬ ПАМ'ЯТІ В КОРЕЇ", 8, &["ДЕНЬ", "ПАМ'ЯТІ", "В КОРЕЇ"]),
        ("tab\there", 6, &["tab", "here"]),
        ("line\nbreak here", 8, &["line", "break", "here"]),
        ("---x---", 3, &["---", "x--", "-"]),
        ("e-mail re-do", 20, &["e-mail re-do"]),
        ("co-op-erative", 4, &["co-", "op-e", "rati", "ve"]),
    ];

    #[test]
    fn matches_cpython_draw_pass() {
        for &(text, width, expected) in DRAW_CASES {
            assert_eq!(wrap(text, width, false, false), expected, "{text:?} @ {width}");
        }
    }

    #[test]
    fn matches_cpython_estimate_pass() {
        // Default TextWrapper: tabs expanded, whitespace replaced by spaces.
        assert_eq!(wrap("tab\there", 6, true, true), ["tab", "here"]);
        assert_eq!(wrap("line\nbreak here", 8, true, true), ["line", "break", "here"]);
        assert_eq!(wrap("a\tb", 20, true, true), ["a       b"]);
    }

    #[test]
    fn splitlines_like_python() {
        assert_eq!(split_lines("a\nb\r\nc\rd\n"), ["a", "b", "c", "d"]);
        assert_eq!(split_lines("a\n\nb"), ["a", "", "b"]);
        assert_eq!(split_lines(""), Vec::<&str>::new());
    }

    #[test]
    fn center_like_python() {
        assert_eq!(py_center("  PYXEL  ", 30), "            PYXEL             ");
        assert_eq!(py_center("ab", 5), "  ab ");
        assert_eq!(py_center("abc", 6), " abc  ");
        assert_eq!(py_center("November 2026", 21), "    November 2026    ");
    }
}
