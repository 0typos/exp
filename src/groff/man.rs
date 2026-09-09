//! man(7) extraction: `.SH`/`.SS` zones, `.TP`/`.IP`/`.HP` tagged
//! paragraphs, docbook-style `.PP` + tag + `.RS` blocks.

use super::lines::Line;
use super::para::Builder;
use crate::page::{Page, ZoneKind};

pub fn extract(lines: &[Line]) -> Page {
    let mut b = Builder::default();
    let mut expecting_title: Option<bool> = None; // Some(is_sub)
    let mut in_table = false;
    let mut table_header = false;
    for line in lines {
        match line {
            Line::Text(t) => {
                if let Some(is_sub) = expecting_title.take() {
                    b.open_zone(t.trim(), is_sub);
                    continue;
                }
                if in_table {
                    if table_header {
                        if t.trim_end().ends_with('.') {
                            table_header = false;
                        }
                        continue;
                    }
                    if t.trim() == "T{" || t.trim() == "T}" {
                        continue;
                    }
                    b.push_line(&t.replace('\t', "  "));
                    continue;
                }
                b.push_text(t);
            }
            Line::Request { name, args } => match name.as_str() {
                "TH" => {
                    b.page.name = args.first().cloned().unwrap_or_default().to_lowercase();
                    b.page.section = args.get(1).cloned().unwrap_or_default();
                }
                "SH" | "SS" => {
                    let is_sub = name == "SS";
                    if args.is_empty() {
                        expecting_title = Some(is_sub);
                    } else {
                        b.open_zone(&args.join(" "), is_sub);
                    }
                }
                "TP" => b.expect_tag(false),
                "TQ" => b.expect_tag(true),
                "IP" => {
                    let tag = args.first().map(String::as_str).unwrap_or("");
                    b.tagged(tag);
                }
                "HP" => b.break_paragraph(),
                "PP" | "LP" | "P" => b.plain_paragraph(),
                "RS" => b.indent(),
                "RE" => b.dedent(),
                "B" | "I" | "SM" | "SB" => {
                    if !args.is_empty() {
                        b.push_text(&args.join(" "));
                    }
                }
                "BR" | "BI" | "IB" | "RB" | "RI" | "IR" => {
                    b.push_text(&args.concat());
                }
                "br" | "ti" => b.newline(),
                // asciidoctor and docbook separate paragraphs (and option
                // tags) with `.sp`; inside a SYNOPSIS it only breaks lines.
                "sp" => {
                    if b.zone_kind() == Some(ZoneKind::Synopsis) {
                        b.newline();
                    } else {
                        b.plain_paragraph();
                    }
                }
                "nf" | "EX" => b.set_nofill(true),
                "fi" | "EE" => b.set_nofill(false),
                "UR" | "MT" => {
                    if let Some(a) = args.first() {
                        b.push_text(a);
                    }
                }
                "UE" | "ME" => {
                    if !args.is_empty() {
                        b.push_glued(&args.concat());
                    }
                }
                "SY" => {
                    b.break_paragraph();
                    b.push_text(&args.join(" "));
                }
                "OP" => b.push_text(&format!("[{}]", args.join(" "))),
                "TS" => {
                    in_table = true;
                    table_header = true;
                    b.newline();
                }
                "TE" => in_table = false,
                _ => {}
            },
        }
    }
    b.finish_page()
}
