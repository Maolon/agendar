use crate::error::{AgendarError, Result};
use crate::model::{BlobRef, ProjectSlug, ReportAnnotation};
use crate::vault::{Vault, read_blob};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnotationDenial {
    LineOutOfRange,
    QuoteNotFound,
}

impl AnnotationDenial {
    pub const fn detail(self) -> &'static str {
        match self {
            Self::LineOutOfRange => "annotation_line_out_of_range",
            Self::QuoteNotFound => "annotation_quote_not_found",
        }
    }
}

pub fn ground_annotations(
    vault: &Vault,
    project: &ProjectSlug,
    doc: &BlobRef,
    items: &[ReportAnnotation],
    field: &str,
) -> Result<()> {
    let bytes = read_blob(vault, project, doc)?;
    let text = String::from_utf8(bytes).map_err(|_| {
        AgendarError::validation_at(
            format!("{field}/doc"),
            "annotation_doc_not_text",
            "The annotated document is not UTF-8 text.",
        )
    })?;
    let document = Document::new(&text);
    for (index, item) in items.iter().enumerate() {
        if let Err(denial) = document.check(item) {
            let (leaf, message) = match denial {
                AnnotationDenial::LineOutOfRange => (
                    "line",
                    format!(
                        "Line {} is past the end of the document ({} lines).",
                        item.anchor.line, document.lines
                    ),
                ),
                AnnotationDenial::QuoteNotFound => (
                    "quote",
                    "The quoted text is not in the document.".to_owned(),
                ),
            };
            return Err(AgendarError::validation_at(
                format!("{field}/items/{index}/anchor/{leaf}"),
                denial.detail(),
                message,
            ));
        }
    }
    Ok(())
}

pub struct Document {
    lines: u32,
    exact: String,
    stripped: String,
    compact: String,
}

impl Document {
    pub fn new(text: &str) -> Self {
        let mut lines: Vec<&str> = text.split('\n').collect();
        if lines.len() > 1 && lines.last() == Some(&"") {
            lines.pop();
        }
        let stripped = strip_markdown(text);
        Self {
            lines: u32::try_from(lines.len()).unwrap_or(u32::MAX),
            exact: fold_whitespace(text),
            compact: without_whitespace(&stripped),
            stripped: fold_whitespace(&stripped),
        }
    }

    pub fn check(
        &self,
        annotation: &ReportAnnotation,
    ) -> std::result::Result<(), AnnotationDenial> {
        if annotation.anchor.line == 0 || annotation.anchor.line > self.lines {
            return Err(AnnotationDenial::LineOutOfRange);
        }
        if self.contains_quote(&annotation.anchor.quote) {
            Ok(())
        } else {
            Err(AnnotationDenial::QuoteNotFound)
        }
    }

    pub fn contains_quote(&self, quote: &str) -> bool {
        let exact = fold_whitespace(quote);
        if exact.is_empty() {
            return false;
        }
        if self.exact.contains(&exact) {
            return true;
        }
        let stripped = strip_markdown(quote);
        let folded = fold_whitespace(&stripped);
        if !folded.is_empty() && self.stripped.contains(&folded) {
            return true;
        }
        let compact = without_whitespace(&stripped);
        !compact.is_empty() && self.compact.contains(&compact)
    }
}

fn fold_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn without_whitespace(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

fn strip_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if is_rule_line(line) {
            out.push('\n');
            continue;
        }
        out.push_str(&strip_inline(strip_block_marker(line)));
        out.push('\n');
    }
    decode_entities(&out)
}

fn is_rule_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
        return true;
    }
    trimmed.len() >= 3
        && trimmed
            .chars()
            .all(|character| matches!(character, '-' | ':' | '|' | '*' | '_' | '=' | ' '))
}

fn strip_block_marker(line: &str) -> &str {
    let mut rest = line.trim_start();
    loop {
        let before = rest;
        if let Some(after) = rest.strip_prefix('>') {
            rest = after.trim_start();
        }
        let hashes = rest.len() - rest.trim_start_matches('#').len();
        if (1..=6).contains(&hashes) && rest[hashes..].starts_with([' ', '\t']) {
            rest = rest[hashes..].trim_start();
        }
        for marker in ["- ", "* ", "+ "] {
            if let Some(after) = rest.strip_prefix(marker) {
                rest = after.trim_start();
            }
        }
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if (1..=9).contains(&digits) {
            let after = &rest[digits..];
            if let Some(after) = after
                .strip_prefix(". ")
                .or_else(|| after.strip_prefix(") "))
            {
                rest = after.trim_start();
            }
        }
        for task in ["[ ] ", "[x] ", "[X] "] {
            if let Some(after) = rest.strip_prefix(task) {
                rest = after.trim_start();
            }
        }
        if rest == before {
            return rest;
        }
    }
}

fn strip_inline(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut index = 0;
    while index < chars.len() {
        let character = chars[index];
        match character {
            ']' if chars.get(index + 1) == Some(&'(') => {
                let mut depth = 0usize;
                let mut end = index + 1;
                while end < chars.len() {
                    match chars[end] {
                        '(' => depth += 1,
                        ')' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    end += 1;
                }
                index = end + 1;
                continue;
            }
            '<' => {
                if let Some(close) = chars[index + 1..].iter().position(|c| *c == '>') {
                    let inner: String = chars[index + 1..index + 1 + close].iter().collect();
                    let tag_like = inner
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_alphabetic() || c == '/' || c == '!');
                    if tag_like && !inner.contains(char::is_whitespace) && inner.contains(':') {
                        out.push_str(&inner);
                        index += close + 2;
                        continue;
                    }
                    if tag_like {
                        out.push(' ');
                        index += close + 2;
                        continue;
                    }
                }
                out.push(character);
            }
            '!' if chars.get(index + 1) == Some(&'[') => {}
            '*' | '_' | '`' | '~' | '[' | ']' | '\\' => {}
            '|' => out.push(' '),
            _ => out.push(character),
        }
        index += 1;
    }
    out
}

fn decode_entities(text: &str) -> String {
    text.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TextQuoteAnchor;

    const REPORT: &str = "# 结论\n\n## 硬件\n\n**Siri 新架构**需 `A17 Pro` 及以上芯片。\n\n- 详见 [苹果文档](https://example.com/doc) 与 <https://example.com/x>\n\n| 型号 | 芯片 |\n|---|---|\n| iPhone 15 Pro | A17 Pro |\n\n> 引用：_斜体_ 与 ~~删除~~\n";

    fn annotation(line: u32, quote: &str) -> ReportAnnotation {
        ReportAnnotation {
            anchor: TextQuoteAnchor {
                block: "2".to_owned(),
                line,
                quote: quote.to_owned(),
                prefix: String::new(),
                suffix: String::new(),
                section: Vec::new(),
            },
            text: "Why?".to_owned(),
        }
    }

    #[test]
    fn an_exact_source_quote_matches() {
        let document = Document::new(REPORT);
        assert_eq!(
            document.check(&annotation(5, "`A17 Pro` 及以上芯片")),
            Ok(())
        );
        assert_eq!(document.check(&annotation(1, "# 结论")), Ok(()));
    }

    #[test]
    fn a_rendered_markdown_quote_matches_its_formatted_source() {
        let document = Document::new(REPORT);
        for quote in [
            "Siri 新架构需 A17 Pro",
            "详见 苹果文档 与 https://example.com/x",
            "iPhone 15 Pro\tA17 Pro",
            "引用：斜体 与 删除",
            "硬件\n\nSiri 新架构需",
            "型号 芯片 iPhone 15 Pro",
        ] {
            assert!(document.contains_quote(quote), "{quote:?} is in the report");
        }
    }

    #[test]
    fn a_fabricated_quote_or_line_is_refused() {
        let document = Document::new(REPORT);
        assert_eq!(
            document.check(&annotation(5, "Siri 新架构需 A16 Bionic")),
            Err(AnnotationDenial::QuoteNotFound)
        );
        assert_eq!(
            document.check(&annotation(5, "苹果文档 与 微软文档")),
            Err(AnnotationDenial::QuoteNotFound)
        );
        assert_eq!(
            document.check(&annotation(99, "Siri 新架构需 A17 Pro")),
            Err(AnnotationDenial::LineOutOfRange)
        );
        assert!(!document.contains_quote("   "));
    }

    #[test]
    fn html_text_matches_without_its_tags() {
        let document = Document::new("<p>Ship <b>both</b> builds &amp; test.</p>\n");
        assert!(document.contains_quote("Ship both builds & test."));
        assert!(!document.contains_quote("Ship three builds"));
    }
}
