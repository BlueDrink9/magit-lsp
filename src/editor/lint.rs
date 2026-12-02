//! Advisory commit-message lint and Signed-off-by trailer helpers.
//!
//! Both helpers operate on the raw editor text, so Git comment lines, a
//! scissors marker and the verbose diff that follows it never count as message
//! content. Diagnostics are advisory: callers publish and clear them but never
//! gate saving, confirming or closing on them.

/// Maximum conventional summary-line width.
pub const SUMMARY_LIMIT: usize = 50;
/// Maximum conventional body-line width.
pub const BODY_LIMIT: usize = 72;

/// One advisory commit-message finding, expressed in zero-based LSP positions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// Zero-based source line.
    pub line: u32,
    /// Inclusive start character on that line.
    pub start: u32,
    /// Exclusive end character on that line.
    pub end: u32,
    /// Human-readable advisory message.
    pub message: &'static str,
}

/// Ignore everything from Git's scissors marker onward, plus comment lines, so
/// the verbose diff Git appends under the scissors is never linted as a body.
fn is_scissors(line: &str) -> bool {
    line.trim_start()
        .starts_with("# ------------------------ >8")
}

/// Whether `line` is a Git comment line and so outside the commit message.
fn is_comment(line: &str) -> bool {
    line.starts_with('#')
}

/// Split raw text into logical lines, dropping a CR from CRLF endings.
fn split_lines(text: &str) -> Vec<&str> {
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

/// Non-comment message lines before the scissors marker, with their source line
/// numbers. Blank lines are retained because they separate summary, body and
/// trailer block.
fn message_lines(text: &str) -> Vec<(u32, &str)> {
    split_lines(text)
        .into_iter()
        .enumerate()
        .take_while(|(_, line)| !is_scissors(line))
        .filter(|(_, line)| !is_comment(line))
        .map(|(index, line)| (index as u32, line))
        .collect()
}

/// Parse one `Token: value` trailer. The token is a single hyphenated word and
/// the value must be non-empty after trimming.
fn parse_trailer(line: &str) -> Option<(&str, &str)> {
    let (token, value) = line.split_once(':')?;
    let token = token.trim_end();
    if token.is_empty()
        || token.chars().any(char::is_whitespace)
        || !token
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
    {
        return None;
    }
    let value = value.trim();
    (!value.is_empty()).then_some((token, value))
}

/// The leading token of a line that is meant to be a trailer (`*-by`), even
/// when its separator or value is malformed.
fn trailer_token(line: &str) -> Option<&str> {
    let token = line
        .split(|character: char| character == ':' || character.is_whitespace())
        .next()?;
    let lower = token.to_ascii_lowercase();
    (lower.ends_with("-by")).then_some(token)
}

/// Whether `line` is exactly the Signed-off-by trailer for `ident`.
fn is_signoff(line: &str, ident: &str) -> bool {
    parse_trailer(line).is_some_and(|(token, value)| {
        token.eq_ignore_ascii_case("Signed-off-by") && value == ident.trim()
    })
}

/// Advisory diagnostics for one commit message.
///
/// Flags an overlong summary, a non-blank second line, overlong body lines,
/// malformed `*-by` trailer lines and unresolved conflict markers. Empty or
/// comment-only messages yield no diagnostics: Git owns their refusal.
pub fn diagnostics(text: &str) -> Vec<Diagnostic> {
    let lines = message_lines(text);
    let mut diagnostics = Vec::new();
    let Some(summary_index) = lines.iter().position(|(_, line)| !line.trim().is_empty()) else {
        return diagnostics;
    };
    let (summary_line, summary) = lines[summary_index];
    let summary_length = summary.chars().count();
    if summary_length > SUMMARY_LIMIT {
        diagnostics.push(Diagnostic {
            line: summary_line,
            start: SUMMARY_LIMIT as u32,
            end: summary_length as u32,
            message: "Summary line is longer than 50 characters",
        });
    }
    if let Some((line, second)) = lines.get(summary_index + 1) {
        if !second.trim().is_empty() {
            diagnostics.push(Diagnostic {
                line: *line,
                start: 0,
                end: second.chars().count() as u32,
                message: "Second line must be blank",
            });
        }
    }
    for (line, body) in lines.iter().skip(summary_index + 1) {
        if !body.trim().is_empty() && body.chars().count() > BODY_LIMIT {
            diagnostics.push(Diagnostic {
                line: *line,
                start: BODY_LIMIT as u32,
                end: body.chars().count() as u32,
                message: "Body line is longer than 72 characters",
            });
        }
    }
    for (line, text) in &lines {
        let trimmed = text.trim_start();
        if trimmed.starts_with("<<<<<<<")
            || trimmed.starts_with("=======")
            || trimmed.starts_with(">>>>>>>")
        {
            diagnostics.push(Diagnostic {
                line: *line,
                start: 0,
                end: text.chars().count() as u32,
                message: "Unresolved conflict marker",
            });
        }
        if trailer_token(text).is_some() && parse_trailer(text).is_none() {
            diagnostics.push(Diagnostic {
                line: *line,
                start: 0,
                end: text.chars().count() as u32,
                message: "Malformed trailer; expected `Token: value`",
            });
        }
    }
    diagnostics
}

/// Append a `Signed-off-by: <ident>` trailer to the message body, before any
/// Git comment block and before a verbose scissors section.
///
/// The body and every comment line are preserved. When the exact trailer is
/// already present in the message body the text is returned unchanged, so
/// repeated invocation never duplicates it. A commented-out trailer does not
/// count as present.
pub fn add_signoff(text: &str, ident: &str) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let lines = split_lines(text);
    let comment_at = lines
        .iter()
        .position(|line| is_comment(line) || is_scissors(line))
        .unwrap_or(lines.len());
    if lines[..comment_at]
        .iter()
        .any(|line| is_signoff(line, ident))
    {
        return text.to_string();
    }
    let mut message_end = comment_at;
    while message_end > 0 && lines[message_end - 1].trim().is_empty() {
        message_end -= 1;
    }
    let trailer = format!("Signed-off-by: {}", ident.trim());
    let mut output: Vec<String> = lines[..message_end]
        .iter()
        .map(|line| (*line).to_string())
        .collect();
    if !output.is_empty() {
        output.push(String::new());
    }
    output.push(trailer);
    if comment_at < lines.len() {
        output.push(String::new());
        output.extend(lines[comment_at..].iter().map(|line| (*line).to_string()));
    } else if text.ends_with('\n') {
        output.push(String::new());
    }
    output.join(newline)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signoff_lands_before_comments_and_is_idempotent() {
        let text = "Summary\n\nBody.\n\n# comment\n";
        let signed = add_signoff(text, "Test User <test@example.com>");
        assert_eq!(
            signed,
            "Summary\n\nBody.\n\nSigned-off-by: Test User <test@example.com>\n\n# comment\n"
        );
        assert_eq!(add_signoff(&signed, "Test User <test@example.com>"), signed);
    }

    #[test]
    fn commented_trailer_does_not_count_as_present() {
        let text = "Summary\n\n# Signed-off-by: Test User <test@example.com>\n";
        let signed = add_signoff(text, "Test User <test@example.com>");
        assert!(signed.contains("\nSigned-off-by: Test User <test@example.com>\n"));
    }

    #[test]
    fn diagnostics_ignore_comments_and_scissors() {
        let text = "Summary\n\nBody.\n# a long comment line that would exceed the body limit if counted\n# ------------------------ >8 ------------------------\ndiff --git a b\n";
        assert!(diagnostics(text).is_empty());
    }

    #[test]
    fn empty_and_comment_only_messages_are_clean() {
        for text in ["", "# comment only\n", "\n\n"] {
            assert!(diagnostics(text).is_empty());
        }
    }
}
