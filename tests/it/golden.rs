//! Golden corpus: `tests/golden/corpus.txt` lists command lines and the
//! (span, page, zone, option) triples they must produce. Tier: fast.
//! Provenance: each entry was checked by hand against explainshell.com
//! and the fixture page text on 2026-09-08. A failing entry means either
//! the matcher regressed or a heuristic needs to become a rule or a TOML
//! special case; never an inline hack.

use crate::common;

use exp::explain::{Explanation, Source};

struct Expect {
    span: String,
    page: String,
    zone: String,
    option: String,
}

struct Case {
    line: String,
    expects: Vec<Expect>,
    lineno: usize,
}

fn parse_corpus(text: &str) -> Vec<Case> {
    let mut cases: Vec<Case> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim_end();
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(cmd) = line.strip_prefix("> ") {
            cases.push(Case {
                line: cmd.to_string(),
                expects: Vec::new(),
                lineno: i + 1,
            });
            continue;
        }
        let fields: Vec<&str> = line.split('\t').map(str::trim).collect();
        assert_eq!(
            fields.len(),
            4,
            "corpus line {}: expected `span<TAB>page(sec)<TAB>zone<TAB>option` got {line:?}",
            i + 1
        );
        let case = cases
            .last_mut()
            .unwrap_or_else(|| panic!("corpus line {}: expectation before any `> command`", i + 1));
        case.expects.push(Expect {
            span: fields[0].to_string(),
            page: fields[1].to_string(),
            zone: fields[2].to_string(),
            option: fields[3].to_string(),
        });
    }
    cases
}

fn matches(ex: &Explanation, e: &Expect) -> bool {
    ex.spans.iter().any(|s| {
        if s.text != e.span {
            return false;
        }
        let Some(f) = ex.footnotes.iter().find(|f| f.n == s.footnote) else {
            return false;
        };
        match &f.source {
            Source::Page(p) => {
                let page_ok = format!("{}({})", p.name, p.section) == e.page;
                let zone_ok = p.zone_title == e.zone;
                let option_ok = match e.option.as_str() {
                    "-" => true,
                    want => {
                        p.option
                            .as_ref()
                            .is_some_and(|o| o.spellings().any(|s| s == want))
                            || p.tag
                                .as_deref()
                                .is_some_and(|t| t.split_whitespace().next() == Some(want))
                    }
                };
                page_ok && zone_ok && option_ok
            }
            Source::Shell { construct, .. } => e.page == "shell" && construct.as_str() == e.zone,
            Source::Unknown { .. } => e.page == "unknown",
        }
    })
}

#[test]
fn golden_corpus_triples_hold() {
    let text = std::fs::read_to_string(common::fixtures().join("../../golden/corpus.txt"))
        .expect("corpus file");
    let cases = parse_corpus(&text);
    assert!(!cases.is_empty(), "corpus has cases");
    let mut ex = common::explainer();
    let mut failures = Vec::new();
    for case in &cases {
        let explanation = ex.explain(&case.line).expect("explain succeeds");
        for e in &case.expects {
            if !matches(&explanation, e) {
                let actual: Vec<String> = explanation
                    .spans
                    .iter()
                    .filter(|s| s.text == e.span)
                    .map(|s| {
                        let f = &explanation.footnotes[s.footnote - 1];
                        format!("{:?}", f.source)
                    })
                    .collect();
                failures.push(format!(
                    "line {} `{}`: span {:?} should map to {} §{} {} but got {}",
                    case.lineno,
                    case.line,
                    e.span,
                    e.page,
                    e.zone,
                    e.option,
                    if actual.is_empty() {
                        "no span with that text".to_string()
                    } else {
                        actual.join(" | ")
                    }
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "golden corpus mismatches:\n{}",
        failures.join("\n")
    );
}
