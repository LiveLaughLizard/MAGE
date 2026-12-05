//! English text to Kokoro's phonemes: MAGE's own phonemizer.
//!
//! Kokoro was trained on the phoneme spelling of misaki (its author's phonemizer), so
//! words are looked up in misaki's pronunciation dictionaries (data downloaded with the
//! model; see `mod.rs`). The rules around them are ours:
//!
//! * a word is looked up as written, then in lower case and capitalised;
//! * `-s`, `-'s`, `-es`, `-ies`, `-ed` and `-ing` are added to a known stem with the
//!   sound English gives them (after misaki's rules);
//! * numbers, years, ordinals, decimals, money and percentages are read as words;
//! * short all-capital words are spelled out (API, URL), and `camelCase` and
//!   `snake_case` names are read part by part;
//! * other unknown words are split into known words where possible, and otherwise
//!   sounded out with simple English letter rules.
//!
//! No tagger decides between pronunciations ("read" now or before): the dictionary's
//! usual one is used.

use std::collections::HashMap;

/// A pronunciation dictionary: gold entries first, then silver.
pub struct Lexicon {
    words: HashMap<String, String>,
    british: bool,
}

/// Symbols Kokoro reads as vowels (for stress and the "the"/"a" choice).
const VOWELS: &str = "AIOQWYaiuæɑɒɔəɛɜɪʊʌᵻ";
/// Punctuation Kokoro takes as is.
const PUNCT: &str = ";:,.!?—…\"()“”";

impl Lexicon {
    /// Reads misaki's gold and silver dictionaries (JSON: word to phonemes, or to a
    /// table of pronunciations by part of speech with a `DEFAULT`).
    pub fn from_json(gold: &str, silver: &str, british: bool) -> anyhow::Result<Lexicon> {
        let mut words = HashMap::new();
        // Silver first, so gold overwrites it.
        for text in [silver, gold] {
            let table: HashMap<String, serde_json::Value> = serde_json::from_str(text)?;
            for (word, value) in table {
                let phonemes = match value {
                    serde_json::Value::String(s) => Some(s),
                    serde_json::Value::Object(map) => map
                        .get("DEFAULT")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned),
                    _ => None,
                };
                if let Some(phonemes) = phonemes {
                    words.insert(word, phonemes);
                }
            }
        }
        Ok(Lexicon { words, british })
    }

    #[cfg(test)]
    pub fn from_pairs(pairs: &[(&str, &str)], british: bool) -> Lexicon {
        Lexicon {
            words: pairs
                .iter()
                .map(|(w, p)| (w.to_string(), p.to_string()))
                .collect(),
            british,
        }
    }

    /// A word as written, in lower case, or capitalised.
    fn get(&self, word: &str) -> Option<&str> {
        if let Some(p) = self.words.get(word) {
            return Some(p);
        }
        let lower = word.to_lowercase();
        if let Some(p) = self.words.get(&lower) {
            return Some(p);
        }
        let mut chars = lower.chars();
        let capital: String = chars
            .next()
            .map(|c| c.to_uppercase().chain(chars).collect())
            .unwrap_or_default();
        self.words.get(&capital).map(String::as_str)
    }

    fn known(&self, word: &str) -> bool {
        self.get(word).is_some()
    }

    /// `-s`: "s" after a voiceless sound, "ᵻz" after a hiss, else "z".
    fn add_s(&self, stem: &str) -> String {
        match stem.chars().last() {
            Some(c) if "ptkfθ".contains(c) => format!("{stem}s"),
            Some(c) if "szʃʒʧʤ".contains(c) => {
                format!("{stem}{}z", if self.british { "ɪ" } else { "ᵻ" })
            }
            _ => format!("{stem}z"),
        }
    }

    /// `-ed`: "t" after a voiceless sound, "ᵻd" after t or d, else "d".
    fn add_ed(&self, stem: &str) -> String {
        match stem.chars().last() {
            Some(c) if "pkfθʃsʧ".contains(c) => format!("{stem}t"),
            Some('d') | Some('t') => format!("{stem}{}d", if self.british { "ɪ" } else { "ᵻ" }),
            _ => format!("{stem}d"),
        }
    }

    /// A word with an ending on a stem the dictionary knows.
    fn with_ending(&self, word: &str) -> Option<String> {
        let w = word.to_lowercase();
        let try_stem = |stem: &str| self.get(stem).map(str::to_owned);
        if let Some(stem) = w.strip_suffix("'s") {
            return try_stem(stem).map(|p| self.add_s(&p));
        }
        if w.len() > 4
            && let Some(stem) = w.strip_suffix("ies")
            && let Some(p) = try_stem(&format!("{stem}y"))
        {
            return Some(self.add_s(&p));
        }
        if w.len() > 3 && w.ends_with('s') && !w.ends_with("ss") {
            if let Some(p) = try_stem(&w[..w.len() - 1]) {
                return Some(self.add_s(&p));
            }
            if w.ends_with("es")
                && let Some(p) = try_stem(&w[..w.len() - 2])
            {
                return Some(self.add_s(&p));
            }
        }
        if w.len() > 4 && w.ends_with("ed") && !w.ends_with("eed") {
            for stem in [&w[..w.len() - 1], &w[..w.len() - 2]] {
                if let Some(p) = try_stem(stem) {
                    return Some(self.add_ed(&p));
                }
            }
            // A doubled consonant: "stopped".
            let stem = &w[..w.len() - 3];
            if w.len() > 5
                && w.as_bytes()[w.len() - 3] == w.as_bytes()[w.len() - 4]
                && let Some(p) = try_stem(stem)
            {
                return Some(self.add_ed(&p));
            }
        }
        if w.len() > 5 && w.ends_with("ing") {
            let base = &w[..w.len() - 3];
            let doubled = base.len() > 2
                && base.as_bytes()[base.len() - 1] == base.as_bytes()[base.len() - 2];
            for stem in [base.to_owned(), format!("{base}e")]
                .into_iter()
                .chain(doubled.then(|| base[..base.len() - 1].to_owned()))
            {
                if let Some(p) = try_stem(&stem) {
                    return Some(format!("{p}ɪŋ"));
                }
            }
        }
        None
    }

    /// Spells a word letter by letter (API: "ˌAˌpˈiˈI").
    fn spell(&self, word: &str) -> String {
        word.chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .filter_map(|c| {
                if c.is_ascii_digit() {
                    return Some(self.words_to_phonemes(&number_words(&c.to_string())));
                }
                self.get(&c.to_ascii_uppercase().to_string())
                    .map(str::to_owned)
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Phonemes for words already in plain English (from numbers).
    fn words_to_phonemes(&self, words: &str) -> String {
        words
            .split_whitespace()
            .map(|w| self.word(w))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// One word's phonemes.
    pub fn word(&self, word: &str) -> String {
        // Tech words said as words, not spelled out.
        if let Some((_, p)) = SAID_AS_WORDS
            .iter()
            .find(|(w, _)| w.eq_ignore_ascii_case(word))
        {
            return (*p).to_owned();
        }
        let letters: Vec<char> = word.chars().filter(|c| c.is_alphabetic()).collect();
        // Short all-capital words are initials: API, URL, CLI.
        let all_caps = letters.len() > 1 && letters.iter().all(|c| c.is_uppercase());
        if all_caps && letters.len() <= 4 && !self.words.contains_key(word) {
            return self.spell(word);
        }
        if let Some(p) = self.get(word) {
            return p.to_owned();
        }
        if let Some(p) = self.with_ending(word) {
            return p;
        }
        // Names in code: camelCase and snake_case read part by part.
        let parts = split_identifier(word);
        if parts.len() > 1 {
            return parts
                .iter()
                .map(|p| self.word(p))
                .collect::<Vec<_>>()
                .join(" ");
        }
        // Initials, and letters with no vowel to say them by ("src", "cfg").
        let vowelless = !letters
            .iter()
            .any(|c| "aeiouy".contains(c.to_ascii_lowercase()));
        if all_caps || (vowelless && letters.len() <= 5) {
            return self.spell(word);
        }
        if let Some(p) = self.compound(word) {
            return p;
        }
        sound_out(&word.to_lowercase())
    }

    /// An unknown word made of two known ones ("codebase" = code + base).
    fn compound(&self, word: &str) -> Option<String> {
        let w = word.to_lowercase();
        let chars: Vec<(usize, char)> = w.char_indices().collect();
        // The longest known first part, each part at least three letters.
        for i in (3..chars.len().saturating_sub(2)).rev() {
            let at = chars[i].0;
            let (left, right) = w.split_at(at);
            if self.known(left) {
                let right_ps = self
                    .get(right)
                    .map(str::to_owned)
                    .or_else(|| self.with_ending(right));
                if let Some(r) = right_ps {
                    // The second part's stress becomes secondary.
                    let left_ps = self.get(left).unwrap_or_default();
                    return Some(format!("{left_ps}{}", r.replace('ˈ', "ˌ")));
                }
            }
        }
        None
    }
}

/// Short capitalised tech words people say as words (most initials are spelled out).
const SAID_AS_WORDS: &[(&str, &str)] = &[
    ("JSON", "ʤˈAsᵊn"),
    ("YAML", "jˈæmᵊl"),
    ("TOML", "tˈɑmᵊl"),
    ("NASA", "nˈæsə"),
    ("ASCII", "ˈæski"),
    ("GIF", "ɡˈɪf"),
    ("JPEG", "ʤˈApɛɡ"),
    ("WASM", "wˈɑzᵊm"),
    ("GUI", "ɡˈui"),
    ("CRUD", "kɹˈʌd"),
];

/// Splits `camelCase`, `PascalCase`, `snake_case` and `kebab-case` into words.
fn split_identifier(word: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = word.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c == '_' || c == '-' {
            if !current.is_empty() {
                parts.push(std::mem::take(&mut current));
            }
            continue;
        }
        let boundary = i > 0
            && c.is_uppercase()
            && (chars[i - 1].is_lowercase()
                || chars.get(i + 1).is_some_and(|n| n.is_lowercase())
                    && chars[i - 1].is_uppercase());
        if boundary && !current.is_empty() {
            parts.push(std::mem::take(&mut current));
        }
        current.push(c);
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

/// Sounds out a word the dictionary doesn't have, with common English spellings.
fn sound_out(word: &str) -> String {
    const RULES: &[(&str, &str)] = &[
        ("tion", "ʃən"),
        ("sion", "ʒən"),
        ("ough", "ʌf"),
        ("igh", "I"),
        ("tch", "ʧ"),
        ("dge", "ʤ"),
        ("sch", "sk"),
        ("th", "θ"),
        ("sh", "ʃ"),
        ("ch", "ʧ"),
        ("ph", "f"),
        ("wh", "w"),
        ("ck", "k"),
        ("ng", "ŋ"),
        ("qu", "kw"),
        ("ee", "i"),
        ("ea", "i"),
        ("oo", "u"),
        ("ai", "A"),
        ("ay", "A"),
        ("oa", "O"),
        ("ow", "O"),
        ("ou", "W"),
        ("oi", "Y"),
        ("oy", "Y"),
        ("au", "ɔ"),
        ("aw", "ɔ"),
        ("ie", "i"),
        ("er", "ɜɹ"),
        ("ar", "ɑɹ"),
        ("or", "ɔɹ"),
        ("ir", "ɜɹ"),
        ("ur", "ɜɹ"),
        ("a", "æ"),
        ("b", "b"),
        ("c", "k"),
        ("d", "d"),
        ("e", "ɛ"),
        ("f", "f"),
        ("g", "ɡ"),
        ("h", "h"),
        ("i", "ɪ"),
        ("j", "ʤ"),
        ("k", "k"),
        ("l", "l"),
        ("m", "m"),
        ("n", "n"),
        ("o", "ɑ"),
        ("p", "p"),
        ("r", "ɹ"),
        ("s", "s"),
        ("t", "t"),
        ("u", "ʌ"),
        ("v", "v"),
        ("w", "w"),
        ("x", "ks"),
        ("y", "i"),
        ("z", "z"),
    ];
    let mut rest: &str = word;
    // A final silent e lengthens the vowel before it: "make", "time", "note".
    let mut long = None;
    let bytes = word.as_bytes();
    if word.len() > 3 && word.ends_with('e') && !b"aeiou".contains(&bytes[word.len() - 2]) {
        let v = bytes[word.len() - 3];
        if b"aeiou".contains(&v) {
            long = Some(word.len() - 3);
            rest = &word[..word.len() - 1];
        }
    }
    let mut out = String::new();
    let mut at = 0;
    while at < rest.len() {
        if Some(at) == long {
            out.push_str(match rest.as_bytes()[at] {
                b'a' => "A",
                b'e' => "i",
                b'i' => "I",
                b'o' => "O",
                _ => "u",
            });
            at += 1;
            continue;
        }
        let tail = &rest[at..];
        match RULES.iter().find(|(g, _)| tail.starts_with(g)) {
            Some((g, p)) => {
                out.push_str(p);
                at += g.len();
            }
            None => at += tail.chars().next().map_or(1, char::len_utf8),
        }
    }
    // A doubled letter is one sound ("clippy").
    let out: String = out.chars().fold(String::new(), |mut s, c| {
        if !s.ends_with(c) || VOWELS.contains(c) {
            s.push(c);
        }
        s
    });
    // Stress the first vowel.
    match out.find(|c| VOWELS.contains(c)) {
        Some(i) => format!("{}ˈ{}", &out[..i], &out[i..]),
        None => out,
    }
}

const ONES: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const TENS: [&str; 10] = [
    "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];

/// A whole number in words (up to the trillions).
fn cardinal(n: u64) -> String {
    fn below_thousand(n: u64) -> String {
        let mut out = Vec::new();
        if n >= 100 {
            out.push(format!("{} hundred", ONES[(n / 100) as usize]));
        }
        let rest = n % 100;
        if rest >= 20 {
            let tens = TENS[(rest / 10) as usize];
            out.push(if rest.is_multiple_of(10) {
                tens.to_owned()
            } else {
                format!("{tens} {}", ONES[(rest % 10) as usize])
            });
        } else if rest > 0 || n == 0 {
            out.push(ONES[rest as usize].to_owned());
        }
        out.join(" ")
    }
    if n == 0 {
        return "zero".into();
    }
    let scales = ["", "thousand", "million", "billion", "trillion"];
    let mut groups = Vec::new();
    let mut n = n;
    while n > 0 {
        groups.push(n % 1000);
        n /= 1000;
    }
    let mut out = Vec::new();
    for (i, group) in groups.iter().enumerate().rev() {
        if *group > 0 && i < scales.len() {
            let words = below_thousand(*group);
            out.push(if scales[i].is_empty() {
                words
            } else {
                format!("{words} {}", scales[i])
            });
        }
    }
    out.join(" ")
}

/// "first", "twenty-second"...: the last word of the cardinal made ordinal.
fn ordinal(n: u64) -> String {
    let words = cardinal(n);
    let (head, last) = match words.rsplit_once(' ') {
        Some((h, l)) => (format!("{h} "), l.to_owned()),
        None => (String::new(), words),
    };
    let last = match last.as_str() {
        "one" => "first".into(),
        "two" => "second".into(),
        "three" => "third".into(),
        "five" => "fifth".into(),
        "eight" => "eighth".into(),
        "nine" => "ninth".into(),
        "twelve" => "twelfth".into(),
        l if l.ends_with('y') => format!("{}ieth", &l[..l.len() - 1]),
        l => format!("{l}th"),
    };
    format!("{head}{last}")
}

/// A number as it's said: a year, an ordinal, a decimal, or a plain count.
fn number_words(token: &str) -> String {
    let lower = token.to_lowercase();
    for suffix in ["st", "nd", "rd", "th"] {
        if let Some(n) = lower.strip_suffix(suffix)
            && let Ok(n) = n.replace(',', "").parse::<u64>()
        {
            return ordinal(n);
        }
    }
    let plain = token.replace(',', "");
    if let Some((whole, frac)) = plain.split_once('.')
        && !frac.is_empty()
        && frac.chars().all(|c| c.is_ascii_digit())
    {
        let whole = whole.parse::<u64>().map(cardinal).unwrap_or_default();
        let digits: Vec<&str> = frac
            .chars()
            .map(|c| ONES[c.to_digit(10).unwrap_or(0) as usize])
            .collect();
        return format!("{whole} point {}", digits.join(" "))
            .trim()
            .to_owned();
    }
    match plain.parse::<u64>() {
        // Years read in pairs: 1984 is "nineteen eighty four", 2026 "twenty twenty six".
        Ok(n) if token.len() == 4 && (1100..2100).contains(&n) && !(2000..2010).contains(&n) => {
            let (high, low) = (n / 100, n % 100);
            match low {
                0 => format!("{} hundred", cardinal(high)),
                1..=9 => format!("{} oh {}", cardinal(high), cardinal(low)),
                _ => format!("{} {}", cardinal(high), cardinal(low)),
            }
        }
        Ok(n) => cardinal(n),
        Err(_) => token
            .chars()
            .filter_map(|c| c.to_digit(10))
            .map(|d| ONES[d as usize])
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// A piece of the text.
#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    Number(String),
    Punct(char),
}

/// Splits text into words, numbers and punctuation, reading symbols as words.
fn tokenize(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_alphabetic() {
            let start = i;
            while i < chars.len()
                && (chars[i].is_alphanumeric()
                    || chars[i] == '_'
                    || (matches!(chars[i], '\'' | '’')
                        && chars.get(i + 1).is_some_and(|n| n.is_alphabetic())))
            {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect::<String>().replace('’', "'");
            tokens.push(Token::Word(word));
            continue;
        }
        if c.is_ascii_digit() || (c == '$' && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit()))
        {
            let money = c == '$';
            if money {
                i += 1;
            }
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_digit()
                    || (matches!(chars[i], ',' | '.')
                        && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit())))
            {
                i += 1;
            }
            let mut number: String = chars[start..i].iter().collect();
            // Ordinal endings stay with the number: 1st, 22nd.
            let rest: String = chars[i..].iter().take(2).collect::<String>().to_lowercase();
            if ["st", "nd", "rd", "th"].contains(&rest.as_str())
                && !chars.get(i + 2).is_some_and(|n| n.is_alphabetic())
            {
                number.push_str(&rest);
                i += 2;
            }
            tokens.push(Token::Number(number));
            if chars.get(i) == Some(&'%') {
                tokens.push(Token::Word("percent".into()));
                i += 1;
            }
            if money {
                tokens.push(Token::Word("dollars".into()));
            }
            continue;
        }
        // Inside a path or name (`src/main.rs`, `docs.rs`), a dot or slash is read out
        // rather than ending a sentence.
        let between = i > 0
            && chars[i - 1].is_alphanumeric()
            && chars.get(i + 1).is_some_and(|n| n.is_alphanumeric());
        match c {
            '.' if between => tokens.push(Token::Word("dot".into())),
            '/' if between => tokens.push(Token::Word("slash".into())),
            '&' => tokens.push(Token::Word("and".into())),
            '+' => tokens.push(Token::Word("plus".into())),
            '@' => tokens.push(Token::Word("at".into())),
            '%' => tokens.push(Token::Word("percent".into())),
            '=' => tokens.push(Token::Word("equals".into())),
            '‘' | '’' | '\'' | '`' => {}
            '–' | '—' => tokens.push(Token::Punct('—')),
            c if PUNCT.contains(c) => tokens.push(Token::Punct(c)),
            // Line breaks and other separators pause like a comma at most.
            '\n' => tokens.push(Token::Punct(',')),
            _ => {}
        }
        i += 1;
    }
    tokens
}

impl Lexicon {
    /// The whole text in phonemes, as Kokoro reads them.
    pub fn phonemize(&self, text: &str) -> String {
        let tokens = tokenize(text);
        // Words first, then "the" and "a" by the sound that follows them.
        let mut sounds: Vec<Option<String>> = tokens
            .iter()
            .map(|t| match t {
                Token::Word(w) => Some(self.word(w)),
                Token::Number(n) => Some(self.words_to_phonemes(&number_words(n))),
                Token::Punct(_) => None,
            })
            .collect();
        for i in 0..tokens.len() {
            let Token::Word(w) = &tokens[i] else { continue };
            let next_vowel = sounds[i + 1..]
                .iter()
                .find_map(|s| s.as_ref())
                .and_then(|s| s.chars().find(|c| *c != 'ˈ' && *c != 'ˌ'))
                .map(|c| VOWELS.contains(c));
            match w.to_lowercase().as_str() {
                "the" => {
                    sounds[i] = Some(
                        if next_vowel == Some(true) {
                            "ði"
                        } else {
                            "ðə"
                        }
                        .into(),
                    )
                }
                "a" if w == "a" => sounds[i] = Some("ɐ".into()),
                _ => {}
            }
        }
        let mut out = String::new();
        for (token, sound) in tokens.iter().zip(sounds) {
            match (token, sound) {
                (Token::Punct(p), _) => {
                    // Opening marks get a space before; the rest attach to the word.
                    if matches!(p, '(' | '“')
                        || (*p == '"'
                            && !out.ends_with(' ')
                            && out.matches('"').count().is_multiple_of(2))
                    {
                        if !out.is_empty() && !out.ends_with(' ') {
                            out.push(' ');
                        }
                        out.push(*p);
                    } else {
                        while out.ends_with(' ') {
                            out.pop();
                        }
                        out.push(*p);
                        out.push(' ');
                    }
                }
                (_, Some(s)) if !s.is_empty() => {
                    if !out.is_empty() && !out.ends_with(' ') && !out.ends_with(['(', '“', '"']) {
                        out.push(' ');
                    }
                    out.push_str(&s);
                }
                _ => {}
            }
        }
        let out = out.trim().to_owned();
        // The v1.0 model reads misaki's older spelling of the flap and glottal stop.
        if self.british {
            out
        } else {
            out.replace('ɾ', "T").replace('ʔ', "t")
        }
    }
}

/// Splits phonemes into pieces of at most `limit` symbols, at sentence ends where it
/// can, then at commas, then at spaces.
pub fn chunks(phonemes: &str, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest: Vec<char> = phonemes.chars().collect();
    while rest.len() > limit {
        let window = &rest[..limit];
        let cut = [".!?…", ";:,—", " "]
            .iter()
            .find_map(|set| window.iter().rposition(|c| set.contains(*c)))
            .map_or(limit, |i| i + 1);
        out.push(rest[..cut].iter().collect::<String>().trim().to_owned());
        rest.drain(..cut);
    }
    let last: String = rest.iter().collect::<String>().trim().to_owned();
    if !last.is_empty() {
        out.push(last);
    }
    out.retain(|c| !c.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lexicon() -> Lexicon {
        Lexicon::from_pairs(
            &[
                ("the", "ði"),
                ("cat", "kˈæt"),
                ("apple", "ˈæpᵊl"),
                ("walk", "wˈɔk"),
                ("want", "wˈɑnt"),
                ("box", "bˈɑks"),
                ("try", "tɹˈI"),
                ("code", "kˈOd"),
                ("base", "bˈAs"),
                ("make", "mˈAk"),
                ("one", "wˈʌn"),
                ("twenty", "twˈɛnti"),
                ("two", "tˈu"),
                ("nineteen", "nˌInˈtin"),
                ("eighty", "ˈAti"),
                ("four", "fˈɔɹ"),
                ("point", "pˈYnt"),
                ("five", "fˈIv"),
                ("percent", "pəɹsˈɛnt"),
                ("dollars", "dˈɑləɹz"),
                ("first", "fˈɜɹst"),
                ("A", "ˈA"),
                ("P", "pˈi"),
                ("I", "ˈI"),
                ("better", "bˈɛɾəɹ"),
                ("file", "fˈIl"),
                ("name", "nˈAm"),
                ("a", "ˈA"),
            ],
            false,
        )
    }

    #[test]
    fn words_endings_and_names() {
        let l = lexicon();
        assert_eq!(l.word("cats"), "kˈæts");
        assert_eq!(l.word("boxes"), "bˈɑksᵻz");
        assert_eq!(l.word("tries"), "tɹˈIz");
        assert_eq!(l.word("walked"), "wˈɔkt");
        assert_eq!(l.word("wanted"), "wˈɑntᵻd");
        assert_eq!(l.word("making"), "mˈAkɪŋ");
        assert_eq!(l.word("Cat"), "kˈæt");
        assert_eq!(l.word("API"), "ˈA pˈi ˈI");
        assert_eq!(l.word("fileName"), "fˈIl nˈAm");
        assert_eq!(l.word("file_name"), "fˈIl nˈAm");
        assert_eq!(l.word("codebase"), "kˈOdbˌAs");
    }

    #[test]
    fn unknown_words_are_sounded_out() {
        assert_eq!(sound_out("blint"), "blˈɪnt");
        assert_eq!(sound_out("frame"), "fɹˈAm");
        assert_eq!(sound_out("thatch"), "θˈæʧ");
        assert_eq!(sound_out("clippy"), "klˈɪpi");
    }

    #[test]
    fn paths_initials_and_tech_words() {
        let l = Lexicon::from_pairs(
            &[
                ("main", "mˈAn"),
                ("dot", "dˈɑt"),
                ("slash", "slˈæʃ"),
                ("S", "ˈɛs"),
                ("R", "ˈɑɹ"),
                ("C", "sˈi"),
            ],
            false,
        );
        assert_eq!(
            l.phonemize("src/main.rs"),
            "ˈɛs ˈɑɹ sˈi slˈæʃ mˈAn dˈɑt ˈɑɹ ˈɛs"
        );
        assert_eq!(l.word("JSON"), "ʤˈAsᵊn");
        // A dot that ends a sentence stays a full stop.
        assert_eq!(l.phonemize("main."), "mˈAn.");
    }

    #[test]
    fn numbers_read_as_words() {
        assert_eq!(number_words("1984"), "nineteen eighty four");
        assert_eq!(number_words("2026"), "twenty twenty six");
        assert_eq!(number_words("2005"), "two thousand five");
        assert_eq!(
            number_words("1,234,567"),
            "one million two hundred thirty four thousand five hundred sixty seven"
        );
        assert_eq!(number_words("3.14"), "three point one four");
        assert_eq!(number_words("21st"), "twenty first");
        assert_eq!(number_words("12th"), "twelfth");
        assert_eq!(number_words("40th"), "fortieth");
        assert_eq!(cardinal(0), "zero");
        assert_eq!(cardinal(105), "one hundred five");
    }

    #[test]
    fn sentences_join_with_punctuation_and_the_right_articles() {
        let l = lexicon();
        assert_eq!(l.phonemize("The cat, the apple!"), "ðə kˈæt, ði ˈæpᵊl!");
        assert_eq!(l.phonemize("a cat"), "ɐ kˈæt");
        assert_eq!(l.phonemize("25% better"), "twˈɛnti fˈIv pəɹsˈɛnt bˈɛTəɹ");
        assert_eq!(l.phonemize("1st"), "fˈɜɹst");
        assert_eq!(l.phonemize("(a cat)"), "(ɐ kˈæt)");
    }

    #[test]
    fn long_text_splits_at_sentence_ends() {
        let text = "aaa bbb. ccc ddd, eee fff";
        assert_eq!(chunks(text, 10), vec!["aaa bbb.", "ccc ddd,", "eee fff"]);
        assert_eq!(chunks("short", 10), vec!["short"]);
        let long: String = "x".repeat(25);
        assert_eq!(chunks(&long, 10).len(), 3);
    }
}

#[cfg(test)]
mod real {
    /// Prints phonemes for sample sentences with the real dictionary, when present.
    #[test]
    #[ignore]
    fn show() {
        let dir = super::super::folder();
        let (Ok(gold), Ok(silver)) = (
            std::fs::read_to_string(dir.join("us_gold.json")),
            std::fs::read_to_string(dir.join("us_silver.json")),
        ) else {
            return;
        };
        let l = super::Lexicon::from_json(&gold, &silver, false).unwrap();
        for text in [
            "I fixed the failing test in src/main.rs, and cargo clippy is clean.",
            "The build took 3.5 seconds on 12 cores; that's 40% faster than in 2024.",
            "Run `just check` before you commit. The API returns JSON with a userName field.",
            "Don't worry — I'll read the logs and update the README's install section.",
        ] {
            println!("{text}\n  {}\n", l.phonemize(text));
        }
    }
}
