//! Markdown des serveurs de langage (survol, documentation) rendu en lignes colorées : titres,
//! listes, code en ligne, liens, et blocs de code colorés par leur grammaire.

use cupride_core::syntax::{Syntax, config_for};
use cupride_core::text::{Rope, TextBuffer};
use cupride_render::Color;

use crate::theme::Theme;
use crate::tooltip::TooltipLine;

/// Lignes rendues de `markdown`.
pub fn markdown_lines(markdown: &str, theme: &Theme) -> Vec<TooltipLine> {
    let mut lines: Vec<TooltipLine> = Vec::new();
    let mut code: Option<(String, Vec<String>)> = None;
    for raw in markdown.lines() {
        let trimmed = raw.trim_start();
        if let Some(fence) = trimmed
            .strip_prefix("```")
            .or_else(|| trimmed.strip_prefix("~~~"))
        {
            match code.take() {
                Some((language, block)) => lines.extend(code_block(&language, &block, theme)),
                None => code = Some((fence.trim().to_owned(), Vec::new())),
            }
            continue;
        }
        if let Some((_, block)) = &mut code {
            block.push(raw.to_owned());
            continue;
        }
        if trimmed.is_empty() {
            if lines.last().is_some_and(|l| !l.text.is_empty()) {
                lines.push(TooltipLine::plain(""));
            }
            continue;
        }
        if is_rule(trimmed) {
            lines.push(TooltipLine::colored("─".repeat(32), theme.border));
            continue;
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            let (text, _) = inline(trimmed[hashes..].trim(), theme);
            lines.push(TooltipLine::colored(text, theme.accent));
            continue;
        }
        let indent = &raw[..raw.len() - trimmed.len()];
        let (bullet, rest) = match trimmed.split_once(' ') {
            Some(("-" | "*" | "+", rest)) => ("• ", rest),
            _ => ("", trimmed),
        };
        let prefix = format!("{indent}{bullet}");
        let (text, spans) = inline(rest, theme);
        let shift = prefix.len();
        lines.push(TooltipLine {
            text: format!("{prefix}{text}"),
            color: None,
            spans: spans
                .into_iter()
                .map(|(r, c)| (r.start + shift..r.end + shift, c))
                .collect(),
        });
    }
    if let Some((language, block)) = code {
        lines.extend(code_block(&language, &block, theme));
    }
    while lines.last().is_some_and(|l| l.text.is_empty()) {
        lines.pop();
    }
    lines
}

/// Ligne de séparation (`---`, `***`, `___`).
fn is_rule(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3
        && ["-", "*", "_"]
            .iter()
            .any(|m| compact.chars().all(|c| c.to_string() == *m))
}

/// Texte en ligne : code entre accents graves (coloré), emphase (marques retirées), liens (leur
/// texte), échappements.
fn inline(text: &str, theme: &Theme) -> (String, Vec<(std::ops::Range<usize>, Color)>) {
    let mut out = String::new();
    let mut spans = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' if i + 1 < chars.len() && chars[i + 1].is_ascii_punctuation() => {
                out.push(chars[i + 1]);
                i += 2;
            }
            '`' => {
                let ticks = chars[i..].iter().take_while(|c| **c == '`').count();
                let close = (i + ticks..chars.len())
                    .find(|&j| chars[j..].iter().take_while(|c| **c == '`').count() == ticks);
                match close {
                    Some(end) => {
                        let content: String = chars[i + ticks..end].iter().collect();
                        let start = out.len();
                        out.push_str(content.trim());
                        spans.push((start..out.len(), theme.syntax.string));
                        i = end + ticks;
                    }
                    None => {
                        out.push(c);
                        i += 1;
                    }
                }
            }
            '*' => {
                // Emphase : les marques disparaissent.
                i += chars[i..].iter().take_while(|c| **c == '*').count();
            }
            '_' if chars.get(i + 1) == Some(&'_') => i += 2,
            '[' => {
                // Lien : [texte](adresse) → texte.
                let close = chars[i..].iter().position(|c| *c == ']').map(|p| p + i);
                match close {
                    Some(end) if chars.get(end + 1) == Some(&'(') => {
                        let target_end =
                            chars[end..].iter().position(|c| *c == ')').map(|p| p + end);
                        let label: String = chars[i + 1..end].iter().collect();
                        let (label, _) = inline(&label, theme);
                        let start = out.len();
                        out.push_str(&label);
                        spans.push((start..out.len(), theme.syntax.function));
                        i = target_end.map_or(end + 1, |t| t + 1);
                    }
                    _ => {
                        out.push(c);
                        i += 1;
                    }
                }
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    (out, spans)
}

/// Bloc de code : coloré par la grammaire de son langage s'il en a une.
fn code_block(language: &str, block: &[String], theme: &Theme) -> Vec<TooltipLine> {
    let language = language.split([',', ' ', '{']).next().unwrap_or_default();
    // Signatures C++ (clangd) : la grammaire C suffit à les colorer.
    let language = match language {
        "cpp" | "c++" | "objc" | "objective-c" => "c",
        other => other,
    };
    let config = (!language.is_empty())
        .then(|| config_for(language))
        .flatten();
    let Some(config) = config else {
        return block
            .iter()
            .map(|line| TooltipLine {
                text: line.clone(),
                color: Some(theme.syntax.string),
                // Une plage vide : la ligne n'est pas coupée.
                spans: vec![(0..0, theme.syntax.string)],
            })
            .collect();
    };
    let code = block.join("\n");
    let rope = Rope::from_text(&code);
    let syntax = Syntax::new(config, &rope, None);
    let spans = syntax.highlights(&rope, 0..code.len());
    let mut lines = Vec::new();
    let mut start = 0;
    for line in block {
        let end = start + line.len();
        let mut line_spans: Vec<(std::ops::Range<usize>, Color)> = spans
            .iter()
            .filter(|(r, _)| r.start < end && r.end > start)
            .map(|(r, h)| {
                (
                    r.start.max(start) - start..r.end.min(end) - start,
                    theme.syntax_color(*h),
                )
            })
            .collect();
        if line_spans.is_empty() {
            line_spans.push((0..0, theme.foreground));
        }
        lines.push(TooltipLine {
            text: line.clone(),
            color: None,
            spans: line_spans,
        });
        start = end + 1;
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(lines: &[TooltipLine]) -> Vec<&str> {
        lines.iter().map(|l| l.text.as_str()).collect()
    }

    #[test]
    fn rendu() {
        let theme = Theme::default();
        let markdown = "```rust\nfn len(&self) -> usize\n```\n\n---\n\n# Titre\n\nRenvoie la **longueur**, en `octets`.\n\n- voir [`Vec::len`](https://doc.rust-lang.org)\n- *rien* \\* d'autre\n\n\n";
        let lines = markdown_lines(markdown, &theme);
        assert_eq!(
            texts(&lines),
            [
                "fn len(&self) -> usize",
                "",
                &"─".repeat(32),
                "",
                "Titre",
                "",
                "Renvoie la longueur, en octets.",
                "",
                "• voir Vec::len",
                "• rien * d'autre",
            ]
        );
        // Code coloré par la grammaire Rust : « fn » en mot-clé.
        assert!(
            lines[0].spans.contains(&(0..2, theme.syntax.keyword)),
            "{:?}",
            lines[0].spans
        );
        // Code en ligne et lien colorés.
        let octets = lines[6].text.find("octets").unwrap();
        assert!(
            lines[6]
                .spans
                .contains(&(octets..octets + 6, theme.syntax.string))
        );
        assert!(
            lines[8]
                .spans
                .iter()
                .any(|(_, c)| *c == theme.syntax.function)
        );
        assert_eq!(lines[4].color, Some(theme.accent), "titre");
    }

    #[test]
    fn blocs_inconnus_et_non_fermes() {
        let theme = Theme::default();
        let lines = markdown_lines("```\nbrut\n```\n```c\nint x;", &theme);
        assert_eq!(texts(&lines), ["brut", "int x;"]);
        assert_eq!(lines[0].color, Some(theme.syntax.string));
        assert!(
            lines[1]
                .spans
                .iter()
                .any(|(_, c)| *c == theme.syntax.r#type)
        );
        assert!(markdown_lines("snake_case_nom", &theme)[0].text == "snake_case_nom");
    }
}
