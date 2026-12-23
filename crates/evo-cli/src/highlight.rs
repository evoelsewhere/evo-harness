//! Colours for code in a reply: comments, strings, numbers, keywords and
//! calls, as the app shows them. One small reader for all languages, line by
//! line: a reply shows its code while it comes.

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Plain,
    Keyword,
    Text,
    Number,
    Comment,
    Function,
}

/// Words that lead a statement in the usual languages.
const KEYWORDS: &str = " as async await break case catch class const continue def default \
    del do done echo elif else enum except export extends false fi final finally fn for from \
    func function global if impl import in interface is lambda let loop match mod module mut \
    new nil none not null or and package pass private pub public raise return select self static \
    struct super switch then this throw trait true try type use var void where while with yield ";

/// The parts of `line`, code in `language`.
pub fn parts(line: &str, language: &str) -> Vec<(char, Kind)> {
    let chars: Vec<char> = line.chars().collect();
    let known = !matches!(
        language,
        "" | "text" | "txt" | "plain" | "output" | "console"
    );
    if !known {
        return chars.into_iter().map(|c| (c, Kind::Plain)).collect();
    }
    let hash = !matches!(
        language,
        "rust"
            | "rs"
            | "js"
            | "javascript"
            | "ts"
            | "typescript"
            | "tsx"
            | "jsx"
            | "go"
            | "java"
            | "c"
            | "cpp"
            | "c++"
            | "cs"
            | "csharp"
            | "css"
            | "json"
            | "swift"
            | "kotlin"
            | "html"
    );
    let dashes = matches!(language, "sql" | "lua" | "haskell");
    let mut shown = Vec::with_capacity(chars.len());
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        let next = chars.get(at + 1).copied();
        let space_before = at == 0 || chars[at - 1].is_whitespace();
        let comment = (c == '#' && hash && space_before)
            || (c == '/' && matches!(next, Some('/' | '*')) && !hash)
            || (c == '-' && next == Some('-') && dashes);
        let (end, kind) = if comment {
            (chars.len(), Kind::Comment)
        } else if matches!(c, '"' | '\'' | '`') {
            match string_end(&chars, at) {
                Some(end) => (end, Kind::Text),
                None => (at + 1, Kind::Plain),
            }
        } else if c.is_ascii_digit() {
            let more = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_');
            (run(&chars, at, more), Kind::Number)
        } else if c.is_alphabetic() || c == '_' {
            let end = run(&chars, at, |c| c.is_alphanumeric() || *c == '_');
            let word: String = chars[at..end].iter().collect();
            let kind = if KEYWORDS.contains(&format!(" {} ", word.to_lowercase())) {
                Kind::Keyword
            } else if chars.get(end) == Some(&'(') {
                Kind::Function
            } else {
                Kind::Plain
            };
            (end, kind)
        } else {
            (at + 1, Kind::Plain)
        };
        shown.extend(chars[at..end].iter().map(|c| (*c, kind)));
        at = end;
    }
    shown
}

fn run(chars: &[char], from: usize, more: impl Fn(&char) -> bool) -> usize {
    let count = chars[from..].iter().take_while(|c| more(c)).count();
    from + count
}

/// After the mark that closes the string that starts at `from`.
fn string_end(chars: &[char], from: usize) -> Option<usize> {
    let mut at = from + 1;
    while at < chars.len() {
        match chars[at] {
            '\\' => at += 1,
            c if c == chars[from] => return Some(at + 1),
            _ => {}
        }
        at += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(line: &str, language: &str) -> Vec<(String, Kind)> {
        parts(line, language)
            .chunk_by(|a, b| a.1 == b.1)
            .map(|run| (run.iter().map(|(c, _)| c).collect(), run[0].1))
            .filter(|(_, kind)| *kind != Kind::Plain)
            .collect()
    }

    #[test]
    fn code_has_its_parts() {
        let words = |list: &[(&str, Kind)]| -> Vec<(String, Kind)> {
            list.iter()
                .map(|(word, kind)| (word.to_string(), *kind))
                .collect()
        };
        assert_eq!(
            seen("def total(x): return x * 10 # \"sum\"", "python"),
            words(&[
                ("def", Kind::Keyword),
                ("total", Kind::Function),
                ("return", Kind::Keyword),
                ("10", Kind::Number),
                ("# \"sum\"", Kind::Comment),
            ])
        );
        assert_eq!(
            seen(r#"let a = "x\"y"; // it's"#, "rust"),
            words(&[
                ("let", Kind::Keyword),
                (r#""x\"y""#, Kind::Text),
                ("// it's", Kind::Comment)
            ])
        );
        assert_eq!(seen("&'a str # 1", "text"), []);
    }

    #[test]
    fn nothing_is_lost() {
        for line in ["", "'", "it's \\", "日本 \"語", "a\\", "#x"] {
            let all: String = parts(line, "sh").iter().map(|(c, _)| c).collect();
            assert_eq!(all, line);
        }
    }
}
