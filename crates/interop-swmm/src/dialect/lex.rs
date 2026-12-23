//! The lexical layer of the predecessor input format (§14.2).
//!
//! Everything here is Tier 1: the accept-set is the predecessor's exactly.
//! A line is at most [`MAX_LINE`] characters — re-measured up to the first
//! `;`, so overflow entirely inside a comment is legal; everything from `;`
//! to end of line is cut before tokenising; at most [`MAX_TOKENS`] tokens per
//! line; a token opening with a double quote runs to the next quote or end of
//! line, the only way to carry a separator inside a value.

/// Maximum characters per input line, comment excluded (`MAXLINE`).
pub const MAX_LINE: usize = 1024;

/// Maximum tokens per input line (`MAXTOKS`).
pub const MAX_TOKENS: usize = 40;

/// A lexical failure on one input line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LexError {
    /// The line exceeds [`MAX_LINE`] characters before its first `;`.
    LineTooLong {
        /// Character count of the offending line up to its first `;`.
        effective_len: usize,
    },
}

/// A file's text without the byte-order mark an editor may have opened it
/// with (§14.2): exactly one, and only at the very start.
pub fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// The portion of a raw line the parser sees: everything before the first
/// `;`. A line whose first token begins with `;` is thereby empty — skipped
/// whole — and a comment may follow data on the same line.
pub fn effective_content(raw: &str) -> &str {
    match raw.find(';') {
        Some(i) => &raw[..i],
        None => raw,
    }
}

/// §14.2 line-length rule: the limit applies to the *effective* content, so
/// overflow lying entirely past a `;` is legal.
pub fn check_line_length(raw: &str) -> Result<(), LexError> {
    let effective_len = effective_content(raw).chars().count();
    if effective_len > MAX_LINE {
        return Err(LexError::LineTooLong { effective_len });
    }
    Ok(())
}

/// Tokenise one line's effective content.
///
/// Separators are spaces, tabs, and carriage returns (line feeds terminate
/// lines before this layer). A token opening with `"` runs to the next `"`
/// or the end of the line, quotes excluded from the token's content.
/// Returns the tokens and how many beyond [`MAX_TOKENS`] were dropped —
/// the predecessor reads the first forty and ignores the rest, so surplus
/// tokens are a warning, never a refusal (§14.2).
pub fn tokenize(content: &str) -> (Vec<&str>, usize) {
    let mut tokens = Vec::new();
    let bytes = content.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Skip separators.
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let token = if bytes[i] == b'"' {
            // Quoted: to the closing quote or end of line.
            let start = i + 1;
            let end = content[start..]
                .find('"')
                .map(|j| start + j)
                .unwrap_or(bytes.len());
            i = if end < bytes.len() { end + 1 } else { end };
            &content[start..end]
        } else {
            let start = i;
            while i < bytes.len() && !matches!(bytes[i], b' ' | b'\t' | b'\r') {
                i += 1;
            }
            &content[start..i]
        };
        tokens.push(token);
    }
    let dropped = tokens.len().saturating_sub(MAX_TOKENS);
    tokens.truncate(MAX_TOKENS);
    (tokens, dropped)
}

/// Parse a token to a **finite** number (§14.2): the `nan`/`inf` spellings
/// and magnitudes overflowing the double range are not numbers to this
/// reader. Sites parse through this extension rather than `str::parse`, so
/// the refusal cannot be forgotten at any one of them.
pub trait FiniteParse {
    /// The token as a finite `f64`, or `Err(())` when it is not a number
    /// or not finite. The unit error mirrors `str::parse` usage at the
    /// call sites, where only the failure itself matters.
    #[allow(clippy::result_unit_err)]
    fn finite_f64(&self) -> Result<f64, ()>;
}

impl FiniteParse for str {
    fn finite_f64(&self) -> Result<f64, ()> {
        match self.parse::<f64>() {
            Ok(v) if v.is_finite() => Ok(v),
            _ => Err(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_overlong_line_is_refused() {
        let raw = "x".repeat(MAX_LINE + 1);
        assert_eq!(
            check_line_length(&raw),
            Err(LexError::LineTooLong {
                effective_len: MAX_LINE + 1
            })
        );
    }

    #[test]
    fn overflow_entirely_past_a_semicolon_is_legal() {
        // 1000 chars of data, then a comment pushing the raw line far past
        // the limit: the length is re-measured up to the first `;`.
        let raw = format!("{} ;{}", "x".repeat(1000), "c".repeat(2000));
        assert_eq!(check_line_length(&raw), Ok(()));
    }

    #[test]
    fn a_comment_may_follow_data_on_the_same_line() {
        let toks = tokenize(effective_content("J1  10.0  ; invert elevation")).0;
        assert_eq!(toks, vec!["J1", "10.0"]);
    }

    #[test]
    fn a_line_opening_with_a_comment_is_empty() {
        let toks = tokenize(effective_content(";; header row")).0;
        assert!(toks.is_empty());
    }

    #[test]
    fn a_quoted_token_carries_separators() {
        let toks = tokenize(r#"GAGE1 "My Rain File.dat" INTENSITY"#).0;
        assert_eq!(toks, vec!["GAGE1", "My Rain File.dat", "INTENSITY"]);
    }

    #[test]
    fn an_unterminated_quote_runs_to_end_of_line() {
        let toks = tokenize(r#"A "runs to the end"#).0;
        assert_eq!(toks, vec!["A", "runs to the end"]);
    }

    #[test]
    fn the_forty_first_token_is_refused() {
        let forty = vec!["t"; MAX_TOKENS].join(" ");
        assert_eq!(tokenize(&forty).0.len(), MAX_TOKENS);
        let forty_one = vec!["t"; MAX_TOKENS + 1].join(" ");
        let (tokens, dropped) = tokenize(&forty_one);
        assert_eq!((tokens.len(), dropped), (40, 1));
    }

    #[test]
    fn tabs_and_carriage_returns_separate_tokens() {
        let toks = tokenize("A\tB\rC").0;
        assert_eq!(toks, vec!["A", "B", "C"]);
    }
}
