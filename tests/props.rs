//! Property tests. Tier: fast (small case counts).

use exsh::knowledge::Knowledge;
use exsh::matcher::{MatchKind, match_args};
use exsh::page::{ArgPolicy, OptSpec, Page, Paragraph, Zone, ZoneKind};
use exsh::shell::{Span, Word};
use proptest::prelude::*;

/// A synthetic page where `a`..`e` take no argument and `f` requires one.
fn page() -> Page {
    let opt = |c: char, policy: ArgPolicy| Paragraph {
        tag: Some(format!("-{c}")),
        text: format!("option {c}"),
        option: Some(OptSpec {
            shorts: vec![format!("-{c}")],
            longs: vec![],
            arg_policy: policy,
            arg_name: (policy != ArgPolicy::None).then(|| "ARG".to_string()),
        }),
    };
    Page {
        name: "syn".into(),
        section: "1".into(),
        zones: vec![
            Zone {
                kind: ZoneKind::Synopsis,
                title: "SYNOPSIS".into(),
                paragraphs: vec![Paragraph {
                    tag: None,
                    text: "syn [OPTION]... FILE".into(),
                    option: None,
                }],
            },
            Zone {
                kind: ZoneKind::Options,
                title: "OPTIONS".into(),
                paragraphs: "abcde"
                    .chars()
                    .map(|c| opt(c, ArgPolicy::None))
                    .chain(std::iter::once(opt('f', ArgPolicy::Required)))
                    .collect(),
            },
        ],
    }
}

fn words(input: &str) -> Vec<Word> {
    let mut out = Vec::new();
    let mut pos = 0;
    for w in input.split(' ') {
        if !w.is_empty() {
            out.push(Word {
                value: w.to_string(),
                span: Span {
                    start: pos,
                    end: pos + w.len(),
                },
                glob: false,
                expansion: false,
            });
        }
        pos += w.len() + 1;
    }
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    /// Every letter of a short group yields exactly one option span, and the
    /// following word is consumed as an argument iff the group ends in `f`.
    #[test]
    fn short_group_expands_to_one_span_per_letter(letters in "[a-e]{1,6}f?", arg in "[a-z]{1,4}") {
        let page = page();
        let knowledge = Knowledge::builtin().expect("knowledge");
        let input = format!("-{letters} {arg}");
        let args = words(&input);
        let result = match_args(&input, &page, "syn", &args, &knowledge, &[]);
        let options = result.matches.iter().filter(|m| m.kind == MatchKind::Option).count();
        prop_assert_eq!(options, letters.len(), "one option span per letter in {}", input);
        let consumed = result.matches.iter().any(|m| m.kind == MatchKind::OptionArg);
        prop_assert_eq!(consumed, letters.ends_with('f'), "argument consumed only after -f in {}", input);
        let operands = result.matches.iter().filter(|m| m.kind == MatchKind::Operand).count();
        prop_assert_eq!(operands, usize::from(!letters.ends_with('f')));
        // Spans never overlap and stay inside the input.
        let mut spans: Vec<Span> = result.matches.iter().map(|m| m.span).collect();
        spans.sort();
        for pair in spans.windows(2) {
            prop_assert!(pair[0].end <= pair[1].start, "spans overlap in {}", input);
        }
        prop_assert!(spans.iter().all(|s| s.end <= input.len()));
    }

    /// Any byte soup parses without panicking and every span is in bounds.
    #[test]
    fn shell_parse_never_panics(input in "[ -~]{0,40}") {
        if let Ok(items) = exsh::shell::parse(&input) {
            for item in items {
                match item {
                    exsh::shell::Item::Command { name, args, .. } => {
                        prop_assert!(name.span.end <= input.len());
                        for a in args {
                            prop_assert!(a.span.start <= a.span.end && a.span.end <= input.len());
                        }
                    }
                    exsh::shell::Item::Construct { span, .. } => {
                        prop_assert!(span.end <= input.len());
                    }
                }
            }
        }
    }

    /// Option tags never panic and preserve the spelling they were given.
    #[test]
    fn option_tag_parser_is_total(tag in "(-[a-zA-Z0-9], )?--[a-z][a-z-]{0,10}(=[A-Z]{1,5}|\\[=[A-Z]{1,5}\\])?") {
        let spec = exsh::optspec::parse_tag(&tag).expect("a well-formed tag parses");
        let long = tag.split(", ").last().unwrap().split(['=', '[']).next().unwrap();
        prop_assert!(spec.longs.iter().any(|l| l == long), "long {} kept from {}", long, tag);
    }
}
