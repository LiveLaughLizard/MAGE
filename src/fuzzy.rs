//! Finding the text an edit means when it isn't copied exactly: models often change
//! quotes, dashes, indentation or spacing when they quote a file back.

/// Typographic punctuation and spaces as their plain forms, one character for one.
fn plain(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' | '\u{2032}' => '\'',
            '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' | '\u{2033}' => '"',
            '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}'
            | '\u{2212}' => '-',
            '\u{00A0}' | '\u{2007}' | '\u{202F}' | '\u{2002}' | '\u{2003}' | '\u{2009}' => ' ',
            other => other,
        })
        .collect()
}

/// `text` with `old` replaced by `new` (every occurrence with `all`), found as
/// [`find_text`] finds it. Returns the new text, how many places changed and how.
pub fn replace(
    text: &str,
    old: &str,
    new: &str,
    all: bool,
) -> anyhow::Result<(String, usize, Matched)> {
    let (ranges, how) = find_text(text, old, all)?;
    let mut out = text.to_owned();
    for range in ranges.iter().rev() {
        out.replace_range(range.clone(), new);
    }
    Ok((out, ranges.len(), how))
}

/// For a failed match: the line of `text` most like the first line of `old`, with its
/// number (from 1), when one shares enough with it to be worth showing.
pub fn closest_line(text: &str, old: &str) -> Option<(usize, String)> {
    let wanted = old.lines().map(str::trim).find(|l| !l.is_empty())?;
    let words = |s: &str| -> std::collections::HashSet<String> {
        s.split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|w| !w.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let target = words(wanted);
    if target.is_empty() {
        return None;
    }
    let (score, number, line) = text
        .lines()
        .enumerate()
        .map(|(i, line)| {
            let shared = words(line).intersection(&target).count();
            (shared, i + 1, line)
        })
        .max_by_key(|(shared, _, _)| *shared)?;
    (score * 2 >= target.len() && score > 0)
        .then(|| (number, line.trim().chars().take(200).collect()))
}

/// How the text was found.
#[derive(Debug, PartialEq, Eq)]
pub enum Matched {
    Exactly,
    /// Typographic quotes, dashes and spaces read as their plain forms.
    IgnoringPunctuation,
    IgnoringIndentation,
    IgnoringSpacing,
}

/// Finds the one place `old` occurs in `text`: exactly; else reading curly quotes,
/// dashes and unusual spaces as plain ones; else line by line ignoring each line's
/// indentation and trailing space; else with every run of whitespace counting as one
/// space. Returns the byte ranges (several with `all`).
pub fn find_text(
    text: &str,
    old: &str,
    all: bool,
) -> anyhow::Result<(Vec<std::ops::Range<usize>>, Matched)> {
    let pick = |found: Vec<std::ops::Range<usize>>, how: Matched| match found.len() {
        0 => None,
        1 => Some(Ok((found, how))),
        _ if all => Some(Ok((found, how))),
        n => Some(Err(anyhow::anyhow!(
            "old_string occurs {n} times; add context to make it unique, or set replace_all"
        ))),
    };
    let exact: Vec<_> = text
        .match_indices(old)
        .map(|(at, m)| at..at + m.len())
        .collect();
    if let Some(result) = pick(exact, Matched::Exactly) {
        return result;
    }
    // Plain punctuation: one character for one, so character positions line up.
    let (plain_text, plain_old) = (plain(text), plain(old));
    if plain_text != text || plain_old != old {
        let starts: Vec<usize> = text
            .char_indices()
            .map(|(i, _)| i)
            .chain([text.len()])
            .collect();
        let found: Vec<_> = plain_text
            .match_indices(&plain_old)
            .map(|(at, m)| {
                let first = plain_text[..at].chars().count();
                let last = first + m.chars().count();
                starts[first]..starts[last]
            })
            .collect();
        if let Some(result) = pick(found, Matched::IgnoringPunctuation) {
            return result;
        }
    }
    // Line by line, ignoring indentation.
    let wanted: Vec<&str> = old.trim_matches('\n').lines().map(str::trim).collect();
    if !wanted.is_empty() && wanted.iter().any(|l| !l.is_empty()) {
        let mut lines = Vec::new();
        let mut at = 0;
        for line in text.split_inclusive('\n') {
            let body = line.trim_end_matches(['\n', '\r']);
            lines.push((at, at + body.len(), body.trim()));
            at += line.len();
        }
        let mut found = Vec::new();
        let mut i = 0;
        while i + wanted.len() <= lines.len() {
            if lines[i..i + wanted.len()]
                .iter()
                .zip(&wanted)
                .all(|((_, _, line), want)| line == want)
            {
                found.push(lines[i].0..lines[i + wanted.len() - 1].1);
                i += wanted.len();
            } else {
                i += 1;
            }
        }
        if let Some(result) = pick(found, Matched::IgnoringIndentation) {
            return result;
        }
    }
    // Any run of whitespace as one space.
    let mut normal = String::new();
    // For each character of `normal`, where it starts in `text`.
    let mut starts = Vec::new();
    let mut in_space = false;
    for (at, c) in text.char_indices() {
        if c.is_whitespace() {
            if !in_space {
                normal.push(' ');
                starts.push(at);
            }
            in_space = true;
        } else {
            normal.push(c);
            starts.push(at);
            in_space = false;
        }
    }
    let wanted = old.split_whitespace().collect::<Vec<_>>().join(" ");
    if !wanted.is_empty() {
        let mut found = Vec::new();
        for (at, _) in normal.match_indices(&wanted) {
            // `at` is a byte offset into `normal`; count characters to map it back.
            let first = normal[..at].chars().count();
            // The last matched character (never a space: `wanted` is trimmed).
            let last = starts[first + wanted.chars().count() - 1];
            let end = last + text[last..].chars().next().map_or(0, char::len_utf8);
            found.push(starts[first]..end);
        }
        if let Some(result) = pick(found, Matched::IgnoringSpacing) {
            return result;
        }
    }
    anyhow::bail!("old_string isn't there; load the skill and copy the text to replace")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::single_range_in_vec_init)] // One matched range, as a list.
    fn tiers_and_hints() {
        let code = "let s = \"it's\"; // a \u{2014} b\n";
        let (ranges, how) = find_text(code, "let s = \"it\u{2019}s\"; // a - b", false).unwrap();
        assert_eq!(how, Matched::IgnoringPunctuation);
        assert_eq!(
            &code[ranges[0].clone()],
            "let s = \"it's\"; // a \u{2014} b"
        );
        assert_eq!(
            find_text("a\n    step one\n  step two\n", "step one\nstep two", false).unwrap(),
            (vec![2..25], Matched::IgnoringIndentation)
        );
        assert_eq!(
            closest_line(
                "fn main() {\n    let total = add(a, b);\n}\n",
                "let total = add(x, y);"
            ),
            Some((2, "let total = add(a, b);".into()))
        );
        assert_eq!(
            closest_line("nothing alike\n", "let total = add(x, y);"),
            None
        );
    }
}
