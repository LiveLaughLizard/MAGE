//! Exact offline commands only. The embedded OpenSky data and matching rules
//! are covered by the MIT attribution in about.hbs.
use super::{Action, scroll};
use std::{collections::HashMap, sync::LazyLock};
use unicode_normalization::UnicodeNormalization;

const DATA: &str = include_str!("../fixtures/opensky-phrases.json");

fn normalize(text: &str) -> String {
    text.nfc()
        .filter(|c| !matches!(c, '\u{0640}' | '\u{064b}'..='\u{0652}'))
        .collect::<String>()
        .to_lowercase()
        .replace('’', "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(['。', '.', '!', '！', '?', '？', '؟', '۔', '।', '።'])
        .trim_end()
        .to_owned()
}

fn language(code: &str) -> &str {
    match code {
        "zh-Hans" | "zh-Hant" | "zh-TW" | "zh-CN" => "zh",
        "pt-PT" => "pt",
        _ => code,
    }
}

fn entries(mut visit: impl FnMut(&str, &str, Action)) {
    let rows: HashMap<String, serde_json::Value> = serde_json::from_str(DATA).unwrap();
    for (code, row) in rows {
        for name in ["up", "down", "calculator", "browser"] {
            let cell = &row[name];
            let phrases = cell
                .as_array()
                .map_or(std::slice::from_ref(cell), Vec::as_slice);
            for phrase in phrases {
                let action = match name {
                    "up" => scroll(-600),
                    "down" => scroll(600),
                    _ => Action::Open { text: name.into() },
                };
                visit(&code, phrase.as_str().unwrap(), action);
            }
        }
    }
}

struct Entry {
    action: Action,
    languages: Vec<String>,
}

static BOOK: LazyLock<HashMap<String, Entry>> = LazyLock::new(|| {
    let mut book = HashMap::new();
    entries(|code, phrase, action| {
        let hit = book.entry(normalize(phrase)).or_insert_with(|| Entry {
            action: action.clone(),
            languages: Vec::new(),
        });
        assert_eq!(hit.action, action, "conflicting embedded shortcut");
        hit.languages.push(language(code).to_owned());
    });
    book
});

pub(super) fn lookup(text: &str, locale: &str) -> Option<Action> {
    let hit = BOOK.get(&normalize(text))?;
    (locale == "auto"
        || hit
            .languages
            .iter()
            .any(|s| s == "en" || s == language(locale)))
    .then(|| hit.action.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assist::commands::{Context, complete, parse_with_context};

    #[test]
    fn every_upstream_phrase_is_a_complete_local_action() {
        let mut count = 0;
        let ctx = Context::default();
        entries(|code, phrase, action| {
            count += 1;
            for lang in [code, "auto"] {
                assert_eq!(
                    parse_with_context(phrase, lang, &ctx),
                    Ok(Some(action.clone())),
                    "{code}: {phrase}"
                );
                assert!(complete(phrase, lang, &ctx));
                let spoken = format!(" {}？！  ", phrase.nfd().collect::<String>());
                assert_eq!(lookup(&spoken, lang), Some(action.clone()));
                assert_eq!(lookup(&format!("not {phrase}"), lang), None);
                assert_eq!(lookup(&format!("{phrase} and exit"), lang), None);
            }
        });
        assert_eq!(count, 404);
        assert_eq!(lookup("向下捲動", "zh-Hans"), Some(scroll(600)));
        assert_eq!(lookup("向下捲動", "en"), None);
        assert_eq!(lookup("Scroll down", "es"), Some(scroll(600)));
    }
}
