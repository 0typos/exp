//! Output formats over a fixture explanation. Tier: fast.

use crate::common;

use exp::render::{Format, render};

#[test]
fn every_format_names_each_footnote_and_token() {
    let mut ex = common::explainer();
    let explanation = ex.explain("tar -xzvf a.tgz").expect("explain");
    for format in [Format::Pretty, Format::Text, Format::Markdown] {
        let out = render(&explanation, format, false, 100);
        for f in &explanation.footnotes {
            assert!(
                out.contains(&format!("{}", f.n)),
                "{format:?} lists footnote {}",
                f.n
            );
        }
        assert!(
            out.contains("a.tgz") && out.contains("--extract"),
            "{format:?} shows tokens and tags"
        );
    }
}

#[test]
fn pretty_table_fits_the_requested_width() {
    let mut ex = common::explainer();
    let explanation = ex
        .explain("rsync -avz --delete src/ dst/")
        .expect("explain");
    let out = render(&explanation, Format::Pretty, false, 80);
    let widest = out.lines().map(|l| l.chars().count()).max().unwrap_or(0);
    assert!(widest <= 80, "widest line is {widest} chars");
    assert!(
        out.contains("\u{250c}") && out.contains("\u{2518}"),
        "box borders present"
    );
}

#[test]
fn markdown_escapes_pipes_and_keeps_one_line_per_footnote() {
    let mut ex = common::explainer();
    let explanation = ex
        .explain("git log --oneline | head -n 5")
        .expect("explain");
    let out = render(&explanation, Format::Markdown, false, 100);
    assert!(
        out.contains("`\\|`"),
        "the pipe token is escaped inside its cell"
    );
    let table_rows = out
        .lines()
        .filter(|l| l.starts_with("| ") && !l.starts_with("| #"))
        .count();
    assert_eq!(table_rows, explanation.footnotes.len());
}
