//! Per-project language and auto-typography: smart quotes, dashes, ellipsis and the Spanish
//! dialogue dash (raya). Everything here works on the text before the caret and returns how to
//! rewrite it as a character is typed.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "en")]
    English,
    #[serde(rename = "es")]
    Spanish,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quotes {
    pub open: char,
    pub close: char,
    pub inner_open: char,
    pub inner_close: char,
}
impl Language {
    pub const ALL: [Language; 2] = [Language::English, Language::Spanish];
    /// BCP 47 tag, used for spellcheck, hyphenation and the `lang` attribute of exports.
    pub fn tag(self) -> &'static str {
        match self {
            Self::English => "en-US",
            Self::Spanish => "es-ES",
        }
    }
    /// Two-letter ISO 639-1 code.
    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Spanish => "es",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Spanish => "Español",
        }
    }
    pub fn from_code(code: &str) -> Option<Self> {
        match code.get(..2)?.to_ascii_lowercase().as_str() {
            "en" => Some(Self::English),
            "es" => Some(Self::Spanish),
            _ => None,
        }
    }
    pub fn quotes(self) -> Quotes {
        match self {
            Self::English => Quotes { open: '“', close: '”', inner_open: '‘', inner_close: '’' },
            Self::Spanish => Quotes { open: '«', close: '»', inner_open: '“', inner_close: '”' },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Typography {
    pub smart_quotes: bool,
    /// `--` becomes an em dash.
    pub em_dash: bool,
    /// `...` becomes an ellipsis character.
    pub ellipsis: bool,
    /// Spanish only: a dash typed at the start of a line, or after a space in a line that starts
    /// with one, becomes a raya.
    pub dialogue_dash: bool,
}
impl Default for Typography {
    fn default() -> Self {
        Self { smart_quotes: true, em_dash: true, ellipsis: true, dialogue_dash: true }
    }
}

/// Replace the `delete_before` characters before the caret with `insert`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replacement {
    pub delete_before: usize,
    pub insert: String,
}

/// Whether a quote typed after `before` opens. Asterisks and dashes take the side of what is
/// before them: `*"Hola"*` opens, `"I was--"` closes, ` —"Yes"` opens.
fn opens(before: &str) -> bool {
    match before.trim_end_matches(['*', '—', '–', '-']).chars().next_back() {
        None => true,
        Some(c) => c.is_whitespace() || "([{<«“‘/\u{a0}".contains(c),
    }
}

/// What typing `typed` after `before` (the text of the current line before the caret) should
/// produce. `None` means insert the character as typed.
pub fn on_type(before: &str, typed: char, language: Language, options: &Typography) -> Option<Replacement> {
    let previous = before.chars().next_back();
    let quotes = language.quotes();
    match typed {
        '"' if options.smart_quotes => {
            let opening = opens(before);
            let count = |c: char| before.chars().filter(|x| *x == c).count() as isize;
            let ch = match language {
                Language::English => if opening { quotes.open } else { quotes.close },
                Language::Spanish => {
                    let outer = count('«') - count('»');
                    let inner = count('“') - count('”');
                    if opening {
                        if outer > 0 { '“' } else { '«' }
                    } else if inner > 0 {
                        '”'
                    } else {
                        '»'
                    }
                }
            };
            Some(Replacement { delete_before: 0, insert: ch.to_string() })
        }
        '\'' if options.smart_quotes => {
            let ch = if previous.is_some_and(char::is_alphanumeric) || !opens(before) {
                '’'
            } else {
                '‘'
            };
            Some(Replacement { delete_before: 0, insert: ch.to_string() })
        }
        // `'90s`: the quote typed before a digit was an apostrophe.
        '0'..='9' if options.smart_quotes && previous == Some('‘') => {
            Some(Replacement { delete_before: 1, insert: format!("’{typed}") })
        }
        '-' => {
            let in_url = before.rsplit(char::is_whitespace).next().is_some_and(|w| w.contains("://") || w.starts_with("www."));
            if options.em_dash && previous == Some('-') && !in_url {
                return Some(Replacement { delete_before: 1, insert: "—".into() });
            }
            if language == Language::Spanish && options.dialogue_dash {
                // `--` typed at the start of a line: the first dash already became a raya.
                if before.trim() == "—" && previous == Some('—') {
                    return Some(Replacement { delete_before: 1, insert: "—".into() });
                }
                let line_start = before.trim().is_empty();
                let in_dialogue = before.trim_start().starts_with('—') && previous.is_some_and(char::is_whitespace);
                if line_start || in_dialogue {
                    return Some(Replacement { delete_before: 0, insert: "—".into() });
                }
            }
            None
        }
        '.' if options.ellipsis && before.ends_with("..") => {
            Some(Replacement { delete_before: 2, insert: "…".into() })
        }
        _ => None,
    }
}

/// The text as typing it on the desktop would have left it: each line replayed through
/// [`on_type`], one character at a time. Only straight quotes, `-`, `.` and a digit after `‘`
/// trigger a rule. Not safe to run twice: the digit rule turns `‘1984’` into `’1984’`, and `---`
/// becomes `—-`; give it only the lines just typed.
pub fn apply(text: &str, language: Language, options: &Typography) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, input) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let start = out.len();
        for c in input.chars() {
            match on_type(&out[start..], c, language, options) {
                Some(r) => {
                    for _ in 0..r.delete_before {
                        out.pop();
                    }
                    out.push_str(&r.insert);
                }
                None => out.push(c),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn english_quotes_and_apostrophes() {
        let o = Typography::default();
        let t = |s: &str| apply(s, Language::English, &o);
        assert_eq!(t("\"Hello,\" she said."), "“Hello,” she said.");
        assert_eq!(t("It's 'quoted' text"), "It’s ‘quoted’ text");
        assert_eq!(t("(\"in parens\")"), "(“in parens”)");
        assert_eq!(t("He said, \"'Tis.\""), "He said, “‘Tis.”");
        assert_eq!(t("rock 'n' roll"), "rock ‘n’ roll");
        assert_eq!(t("don't"), "don’t");
    }
    #[test]
    fn dashes_and_ellipsis() {
        let o = Typography::default();
        assert_eq!(apply("wait--what...", Language::English, &o), "wait—what…");
        assert_eq!(apply("a-b", Language::English, &o), "a-b");
        let off = Typography { em_dash: false, ellipsis: false, smart_quotes: false, dialogue_dash: false };
        assert_eq!(apply("a--b... \"x\"", Language::English, &off), "a--b... \"x\"");
    }
    #[test]
    fn spanish_quotes_nest_and_dialogue_uses_the_raya() {
        let o = Typography::default();
        let t = |s: &str| apply(s, Language::Spanish, &o);
        assert_eq!(t("Dijo \"hola\" y se fue"), "Dijo «hola» y se fue");
        assert_eq!(t("Dijo \"ella dijo \"no\" a todo\" y se fue"), "Dijo «ella dijo “no” a todo» y se fue");
        assert_eq!(t("-Hola -dijo Juan--. Adiós."), "—Hola —dijo Juan—. Adiós.");
        assert_eq!(t("--Hola"), "—Hola");
        assert_eq!(t("co-operar"), "co-operar");
        let plain = Typography { dialogue_dash: false, ..o };
        assert_eq!(apply("-Hola", Language::Spanish, &plain), "-Hola");
        // The raya is Spanish only.
        assert_eq!(apply("-Hello", Language::English, &o), "-Hello");
    }
    #[test]
    fn quotes_after_asterisks_dashes_and_digits() {
        let o = Typography::default();
        let t = |s: &str| apply(s, Language::English, &o);
        assert_eq!(t("*\"Hola\"*"), "*“Hola”*");
        assert_eq!(t("\"I was--\""), "“I was—”");
        assert_eq!(t("Yes --\"no\""), "Yes —“no”");
        assert_eq!(t("the '90s"), "the ’90s");
        assert_eq!(t("see http://a.b/x--y"), "see http://a.b/x--y");
    }
    #[test]
    fn the_pass_on_saved_text_keeps_lines_and_runs_twice_the_same() {
        let o = Typography::default();
        let once = apply("\"Hi,\" she said--it's 'late'...\n\"New line\" $$ a *note* $$\n", Language::English, &o);
        assert_eq!(once, "“Hi,” she said—it’s ‘late’…\n“New line” $$ a *note* $$\n");
        assert_eq!(apply(&once, Language::English, &o), once);
    }
    #[test]
    fn languages_round_trip_through_codes() {
        for l in Language::ALL {
            assert_eq!(Language::from_code(l.code()), Some(l));
            assert_eq!(Language::from_code(l.tag()), Some(l));
        }
        assert_eq!(Language::from_code("fr"), None);
        let json = serde_json::to_string(&Language::Spanish).unwrap();
        assert_eq!(json, "\"es\"");
    }
}
