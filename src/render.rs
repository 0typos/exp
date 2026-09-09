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
    for f in &ex.footnotes {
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
