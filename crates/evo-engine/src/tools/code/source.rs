//! A program's source and its optional first line
//! `// @options: {"max_output_tokens": n, "timeout_ms": n}`
//! (docs/features/code-mode/spec.md, FR-30). The messages are pi's
//! (`packages/codemode/src/source.ts`), so a model that knows one knows the
//! other.

/// The options line's prefix.
pub const OPTIONS_PREFIX: &str = "// @options:";
/// The largest `timeout_ms` (what a JavaScript timer accepts).
pub const MAX_TIMEOUT_MS: u64 = 2_147_483_647;
/// `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// A program ready to run: the code, with the options line (if any) turned
/// into an empty line so error lines stay right, and the options it set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Source {
    pub code: String,
    pub max_output_tokens: Option<u64>,
    pub timeout_ms: Option<u64>,
}

/// Read `input` as a program; an error message when it cannot run.
pub fn parse(input: &str) -> Result<Source, String> {
    if input.trim().is_empty() {
        return Err(
            "Expected JavaScript source text (non-empty). Provide JS only, optionally \
                    with a first line `// @options: {\"max_output_tokens\": 1000}`."
                .into(),
        );
    }
    let is_options = |line: &str| line.trim_start().starts_with(OPTIONS_PREFIX);
    if let Some(at) = input.split('\n').skip(1).position(is_options) {
        return Err(format!(
            "The {OPTIONS_PREFIX} line must be the first line of the input; found one on line {}",
            at + 2
        ));
    }
    let first_end = input.find('\n').unwrap_or(input.len());
    let first = input[..first_end]
        .strip_suffix('\r')
        .unwrap_or(&input[..first_end]);
    if !is_options(first) {
        return Ok(Source {
            code: input.to_owned(),
            ..Default::default()
        });
    }
    let rest = &input[first.len()..];
    if rest.trim().is_empty() {
        return Err(
            "The @options line must be followed by JavaScript source on subsequent lines".into(),
        );
    }
    let json = first.trim_start()[OPTIONS_PREFIX.len()..].trim();
    const FIELDS: &str = "supported fields `max_output_tokens` and `timeout_ms`";
    let value: serde_json::Value = serde_json::from_str(json)
        .map_err(|error| format!("@options must be valid JSON with {FIELDS}: {error}"))?;
    let fields = value
        .as_object()
        .ok_or_else(|| format!("@options must be a JSON object with {FIELDS}"))?;
    let mut source = Source {
        code: rest.to_owned(),
        ..Default::default()
    };
    for (key, value) in fields {
        match key.as_str() {
            "max_output_tokens" => {
                source.max_output_tokens =
                    Some(integer(value).filter(|n| *n <= MAX_SAFE_INTEGER).ok_or(
                        "@options field `max_output_tokens` must be a non-negative safe integer",
                    )?)
            }
            "timeout_ms" => source.timeout_ms = Some(
                integer(value)
                    .filter(|n| (1..=MAX_TIMEOUT_MS).contains(n))
                    .ok_or(
                        "@options field `timeout_ms` must be a positive integer up to 2147483647",
                    )?,
            ),
            other => {
                return Err(format!(
                    "@options only supports `max_output_tokens` and `timeout_ms`; got `{other}`"
                ))
            }
        }
    }
    Ok(source)
}

/// A non-negative whole number, as JavaScript's `Number.isInteger` sees it
/// (`2.0` is one).
fn integer(value: &serde_json::Value) -> Option<u64> {
    if let Some(n) = value.as_u64() {
        return Some(n);
    }
    let n = value.as_f64()?;
    (n >= 0.0 && n.fract() == 0.0 && n <= MAX_SAFE_INTEGER as f64).then_some(n as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIELDS: &str = "supported fields `max_output_tokens` and `timeout_ms`";

    #[test]
    fn plain_code_has_no_options() {
        assert_eq!(
            parse("1 + 1").unwrap(),
            Source {
                code: "1 + 1".into(),
                ..Default::default()
            }
        );
    }

    #[test]
    fn the_first_line_sets_options_and_stays_as_an_empty_line() {
        let source = parse(
            "// @options: {\"max_output_tokens\": 2000, \"timeout_ms\": 60000}\nconst a = 1;\na",
        )
        .unwrap();
        assert_eq!(source.code, "\nconst a = 1;\na");
        assert_eq!(source.max_output_tokens, Some(2000));
        assert_eq!(source.timeout_ms, Some(60000));
        // Windows line ends and leading spaces are fine.
        let source = parse("  // @options: {\"timeout_ms\": 5}\r\nx").unwrap();
        assert_eq!(source.code, "\r\nx");
        assert_eq!(source.timeout_ms, Some(5));
        assert_eq!(parse("// @options: {}\nx").unwrap().code, "\nx");
    }

    #[test]
    fn empty_input_is_refused() {
        for input in ["", "  \n\t"] {
            assert_eq!(
                parse(input).unwrap_err(),
                "Expected JavaScript source text (non-empty). Provide JS only, optionally with a \
                 first line `// @options: {\"max_output_tokens\": 1000}`."
            );
        }
    }

    #[test]
    fn the_options_line_must_be_first() {
        assert_eq!(
            parse("const a = 1;\n\n// @options: {\"timeout_ms\": 5}\na").unwrap_err(),
            "The // @options: line must be the first line of the input; found one on line 3"
        );
    }

    #[test]
    fn the_options_must_be_a_json_object_of_known_fields() {
        assert_eq!(
            parse("// @options: [1]\nx").unwrap_err(),
            format!("@options must be a JSON object with {FIELDS}")
        );
        let invalid = parse("// @options: {nope}\nx").unwrap_err();
        assert!(
            invalid.starts_with(&format!("@options must be valid JSON with {FIELDS}: ")),
            "{invalid}"
        );
        assert_eq!(
            parse("// @options: {\"timeout\": 5}\nx").unwrap_err(),
            "@options only supports `max_output_tokens` and `timeout_ms`; got `timeout`"
        );
    }

    #[test]
    fn the_fields_must_be_in_range() {
        for bad in ["-1", "1.5", "\"10\"", "9007199254740992"] {
            assert_eq!(
                parse(&format!("// @options: {{\"max_output_tokens\": {bad}}}\nx")).unwrap_err(),
                "@options field `max_output_tokens` must be a non-negative safe integer",
                "{bad}"
            );
        }
        assert_eq!(
            parse("// @options: {\"max_output_tokens\": 0}\nx")
                .unwrap()
                .max_output_tokens,
            Some(0)
        );
        for bad in ["0", "-5", "2.5", "2147483648", "null"] {
            assert_eq!(
                parse(&format!("// @options: {{\"timeout_ms\": {bad}}}\nx")).unwrap_err(),
                "@options field `timeout_ms` must be a positive integer up to 2147483647",
                "{bad}"
            );
        }
        assert_eq!(
            parse("// @options: {\"timeout_ms\": 2147483647}\nx")
                .unwrap()
                .timeout_ms,
            Some(MAX_TIMEOUT_MS)
        );
    }

    #[test]
    fn the_options_line_needs_code_after_it() {
        for input in ["// @options: {}", "// @options: {}\n  \n"] {
            assert_eq!(
                parse(input).unwrap_err(),
                "The @options line must be followed by JavaScript source on subsequent lines"
            );
        }
    }
}
