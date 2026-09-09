//! Text and JSON rendering of an [`Explanation`].

use std::fmt::Write as _;

use anstyle::{AnsiColor, Color, Style};

use crate::explain::{Explanation, Source, SpanExplanation};
use crate::matcher::Confidence;

const PALETTE: [AnsiColor; 6] = [
    AnsiColor::BrightCyan,
    AnsiColor::BrightGreen,
    AnsiColor::BrightYellow,
    AnsiColor::BrightMagenta,
    AnsiColor::BrightBlue,
    AnsiColor::BrightRed,
];

fn style_for(n: usize, color: bool) -> Style {
    if !color {
        return Style::new();
    }
    Style::new()
        .fg_color(Some(Color::Ansi(PALETTE[(n - 1) % PALETTE.len()])))
        .underline()
}

fn paint(style: Style, text: &str) -> String {
    if style == Style::new() {
        return text.to_string();
    }
    format!("{style}{text}{style:#}")
}

pub fn json(ex: &Explanation) -> String {
    serde_json::to_string_pretty(ex).expect("invariant: explanation serializes")
}

/// The input with spans highlighted, a ruler of footnote numbers, then
/// the footnotes.
pub fn text(ex: &Explanation, color: bool) -> String {
    let mut out = String::new();
    if ex.input.contains('\n') {
        for s in &ex.spans {
            let _ = writeln!(
                out,
                "{}  [{}]",
                paint(style_for(s.footnote, color), &s.text),
                s.footnote
            );
        }
    } else {
        out.push_str(&highlighted_input(ex, color));
        out.push('\n');
        for line in ruler(ex, color) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    if !ex.footnotes.is_empty() {
        out.push('\n');
    }
    for (i, f) in ex.footnotes.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let style = style_for(f.n, color);
        let label = paint(
            style.underline_color(None).effects(anstyle::Effects::new()),
            &format!("[{}]", f.n),
        );
        let low = ex
            .spans
            .iter()
            .filter(|s| s.footnote == f.n)
            .all(|s| s.confidence == Confidence::Low);
        let (header, body) = footnote_parts(&f.source, low);
        let _ = writeln!(out, "{label} {header}");
        for line in body.lines() {
            let _ = writeln!(out, "    {line}");
        }
    }
    out
}

fn footnote_parts(source: &Source, low: bool) -> (String, String) {
    match source {
        Source::Page(p) => {
            let mut header = format!("{}({}) \u{a7}{}", p.name, p.section, p.zone_title);
            if low {
                header.push_str(" (low confidence)");
            }
            match &p.tag {
                Some(t) => {
                    header.push_str(" \u{2014} ");
                    header.push_str(t);
                    (header, p.text.clone())
                }
                None => {
                    let mut lines = p.text.lines();
                    let first = lines.next().unwrap_or("");
                    header.push_str(" \u{2014} ");
                    header.push_str(first);
                    (header, lines.collect::<Vec<_>>().join("\n"))
                }
            }
        }
        Source::Shell { construct, text } => {
            (format!("shell \u{a7}{}", construct.as_str()), text.clone())
        }
        Source::Unknown { reason } => (format!("unknown \u{2014} {reason}"), String::new()),
    }
}

/// Innermost spans get colour; enclosing spans only get a ruler mark.
fn innermost(ex: &Explanation) -> Vec<&SpanExplanation> {
    ex.spans
        .iter()
        .filter(|s| {
            !ex.spans.iter().any(|o| {
                (o.start, o.end) != (s.start, s.end) && o.start >= s.start && o.end <= s.end
            })
        })
        .collect()
}

fn highlighted_input(ex: &Explanation, color: bool) -> String {
    let mut out = String::new();
    let mut pos = 0;
    for s in innermost(ex) {
        if s.start < pos {
            continue;
        }
        out.push_str(&ex.input[pos..s.start]);
        out.push_str(&paint(
            style_for(s.footnote, color),
            &ex.input[s.start..s.end],
        ));
        pos = s.end;
    }
    out.push_str(&ex.input[pos..]);
    out
}

/// Lines of footnote numbers placed under the column where each span starts.
fn ruler(ex: &Explanation, color: bool) -> Vec<String> {
    let mut lines: Vec<Vec<Option<(char, usize)>>> = Vec::new();
    for s in &ex.spans {
        let col = ex.input[..s.start].chars().count();
        let label = s.footnote.to_string();
        let width = label.chars().count() + 1;
        let line = (0..lines.len())
            .find(|&i| (col..col + width).all(|c| lines[i].get(c).copied().flatten().is_none()))
            .unwrap_or_else(|| {
                lines.push(Vec::new());
                lines.len() - 1
            });
        let row = &mut lines[line];
        if row.len() < col + width {
            row.resize(col + width, None);
        }
        for (k, ch) in label.chars().enumerate() {
            row[col + k] = Some((ch, s.footnote));
        }
        row[col + width - 1] = Some((' ', 0));
    }
    lines
        .into_iter()
        .map(|row| {
            let mut s = String::new();
            for cell in row {
                match cell {
                    Some((ch, n)) if n > 0 => s.push_str(&paint(
                        style_for(n, color)
                            .underline_color(None)
                            .effects(anstyle::Effects::new()),
                        &ch.to_string(),
                    )),
                    Some((ch, _)) => s.push(ch),
                    None => s.push(' '),
                }
            }
            s.trim_end().to_string()
        })
        .collect()
}

// ---------------------------------------------------------------------
// Output formats

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Format {
    /// Highlighted command line plus a table of footnotes.
    #[default]
    Pretty,
    /// Highlighted command line, ruler, and plain footnotes.
    Text,
    Json,
    Markdown,
}

impl Format {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "pretty" => Self::Pretty,
            "text" => Self::Text,
            "json" => Self::Json,
            "markdown" | "md" => Self::Markdown,
            _ => return None,
        })
    }
}

/// Render in the requested format. `width` is the terminal width used
/// for wrapping in the pretty format.
pub fn render(ex: &Explanation, format: Format, color: bool, width: usize) -> String {
    match format {
        Format::Pretty => pretty(ex, color, width),
        Format::Text => text(ex, color),
        Format::Json => json(ex),
        Format::Markdown => markdown(ex),
    }
}

/// One table row per footnote: the spans that share it, its source, and
/// the explanation.
struct Row {
    n: usize,
    tokens: Vec<String>,
    source: String,
    low: bool,
    /// Option tag or first line, shown before the body.
    head: Option<String>,
    body: String,
}

impl Row {
    fn joined(&self, sep: &str) -> String {
        match (&self.head, self.body.is_empty()) {
            (Some(h), true) => h.clone(),
            (Some(h), false) => format!("{h}{sep}{}", self.body),
            (None, _) => self.body.clone(),
        }
    }
}

fn rows(ex: &Explanation) -> Vec<Row> {
    ex.footnotes
        .iter()
        .map(|f| {
            let spans: Vec<&SpanExplanation> =
                ex.spans.iter().filter(|s| s.footnote == f.n).collect();
            let mut tokens: Vec<String> = Vec::new();
            for s in &spans {
                if !tokens.contains(&s.text) {
                    tokens.push(s.text.clone());
                }
            }
            let low = spans.iter().all(|s| s.confidence == Confidence::Low);
            let (source, head, body) = match &f.source {
                Source::Page(p) => (
                    format!("{}({}) \u{a7}{}", p.name, p.section, p.zone_title),
                    p.tag.clone(),
                    p.text.clone(),
                ),
                Source::Shell { construct, text } => (
                    format!("shell \u{a7}{}", construct.as_str()),
                    None,
                    text.clone(),
                ),
                Source::Unknown { reason } => ("unknown".to_string(), None, reason.clone()),
            };
            Row {
                n: f.n,
                tokens,
                source,
                low,
                head,
                body,
            }
        })
        .collect()
}

/// Greedy word wrap that keeps existing line breaks and hard-breaks
/// words longer than the width.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    let mut out = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            out.push(String::new());
            continue;
        }
        let mut current = String::new();
        for word in line.split_whitespace() {
            let mut word = word.to_string();
            loop {
                let fits = current.chars().count()
                    + usize::from(!current.is_empty())
                    + word.chars().count()
                    <= width;
                if fits {
                    if !current.is_empty() {
                        current.push(' ');
                    }
                    current.push_str(&word);
                    break;
                }
                if current.is_empty() {
                    // Hard-break a word longer than the column.
                    let head: String = word.chars().take(width).collect();
                    let rest: String = word.chars().skip(width).collect();
                    out.push(head);
                    word = rest;
                    if word.is_empty() {
                        break;
                    }
                } else {
                    out.push(std::mem::take(&mut current));
                }
            }
        }
        if !current.is_empty() {
            out.push(current);
        }
    }
    out
}

fn pad(s: &str, width: usize) -> String {
    let len = s.chars().count();
    let mut out = s.to_string();
    out.extend(std::iter::repeat_n(' ', width.saturating_sub(len)));
    out
}

const MAX_BODY_LINES: usize = 12;

fn pretty(ex: &Explanation, color: bool, width: usize) -> String {
    let mut out = String::new();
    if ex.input.contains('\n') {
        for s in &ex.spans {
            let _ = writeln!(
                out,
                "{}  [{}]",
                paint(style_for(s.footnote, color), &s.text),
                s.footnote
            );
        }
    } else {
        out.push_str(&highlighted_input(ex, color));
        out.push('\n');
        for line in ruler(ex, color) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    let rows = rows(ex);
    if rows.is_empty() {
        return out;
    }
    out.push('\n');
    let dim = if color {
        Style::new().dimmed()
    } else {
        Style::new()
    };
    let bold = if color {
        Style::new().bold()
    } else {
        Style::new()
    };
    // Column widths: number, tokens, source, explanation.
    let n_w = rows
        .iter()
        .map(|r| r.n.to_string().len())
        .max()
        .unwrap_or(1);
    let token_w = rows
        .iter()
        .flat_map(|r| r.tokens.iter().map(|t| t.chars().count()))
        .max()
        .unwrap_or(5)
        .clamp(5, 24);
    let natural_source = rows
        .iter()
        .map(|r| r.source.chars().count())
        .max()
        .unwrap_or(6)
        .clamp(6, 36);
    // Borders and padding take 13 columns; the body keeps at least 30 and
    // the source column gives way first when the terminal is narrow.
    let available = width.saturating_sub(n_w + token_w + 13);
    let source_w = natural_source.min(available.saturating_sub(30)).max(10);
    let body_w = available.saturating_sub(source_w).max(30);
    let line = |l: &str, m: &str, r: &str| -> String {
        let seg = |w: usize| "\u{2500}".repeat(w + 2);
        format!(
            "{}{}{}{}{}{}{}{}{}",
            paint(dim, l),
            paint(dim, &seg(n_w)),
            paint(dim, m),
            paint(dim, &seg(token_w)),
            paint(dim, m),
            paint(dim, &seg(source_w)),
            paint(dim, m),
            paint(dim, &seg(body_w)),
            paint(dim, r)
        )
    };
    let bar = paint(dim, "\u{2502}");
    let _ = writeln!(out, "{}", line("\u{250c}", "\u{252c}", "\u{2510}"));
    let _ = writeln!(
        out,
        "{bar} {} {bar} {} {bar} {} {bar} {} {bar}",
        paint(bold, &pad("#", n_w)),
        paint(bold, &pad("token", token_w)),
        paint(bold, &pad("source", source_w)),
        paint(bold, &pad("explanation", body_w))
    );
    let _ = writeln!(out, "{}", line("\u{251c}", "\u{253c}", "\u{2524}"));
    for (i, row) in rows.iter().enumerate() {
        if i > 0 {
            let _ = writeln!(out, "{}", line("\u{251c}", "\u{253c}", "\u{2524}"));
        }
        let style = style_for(row.n, color)
            .underline_color(None)
            .effects(anstyle::Effects::new());
        let mut tokens: Vec<String> = row.tokens.iter().flat_map(|t| wrap(t, token_w)).collect();
        let mut source = wrap(&row.source, source_w);
        if row.low {
            source.push("(low)".to_string());
        }
        let mut body = wrap(&row.joined("\n"), body_w);
        if body.len() > MAX_BODY_LINES {
            let extra = body.len() - (MAX_BODY_LINES - 1);
            body.truncate(MAX_BODY_LINES - 1);
            body.push(format!(
                "\u{2026} {extra} more lines; --format text shows all"
            ));
        }
        let height = tokens.len().max(source.len()).max(body.len()).max(1);
        tokens.resize(height, String::new());
        source.resize(height, String::new());
        body.resize(height, String::new());
        for k in 0..height {
            let num = if k == 0 {
                row.n.to_string()
            } else {
                String::new()
            };
            let _ = writeln!(
                out,
                "{bar} {} {bar} {} {bar} {} {bar} {} {bar}",
                paint(style, &pad(&num, n_w)),
                paint(style, &pad(&tokens[k], token_w)),
                pad(&source[k], source_w),
                pad(&body[k], body_w)
            );
        }
    }
    let _ = writeln!(out, "{}", line("\u{2514}", "\u{2534}", "\u{2518}"));
    out
}

fn markdown(ex: &Explanation) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "```sh\n{}\n```\n", ex.input);
    let _ = writeln!(out, "| # | token | source | explanation |");
    let _ = writeln!(out, "|---|---|---|---|");
    let cell = |s: &str| {
        s.replace('|', "\\|")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    for row in rows(ex) {
        let tokens = row
            .tokens
            .iter()
            .map(|t| {
                if t.contains('`') {
                    cell(t)
                } else {
                    format!("`{}`", cell(t))
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let source = if row.low {
            format!("{} (low confidence)", cell(&row.source))
        } else {
            cell(&row.source)
        };
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} |",
            row.n,
            tokens,
            source,
            cell(&row.joined(" \u{2014} "))
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_respects_width_and_breaks_long_words() {
        let lines = wrap("aaa bbb ccc dddddddddddd", 8);
        assert_eq!(lines, vec!["aaa bbb", "ccc", "dddddddd", "dddd"]);
        assert!(wrap("x\n\ny", 8).len() == 3, "paragraph breaks survive");
    }
}
