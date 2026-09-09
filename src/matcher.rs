//! Match a command's argument words against the option paragraphs of its
//! page. Returns spans with paragraph references and the points where
//! control passes to another page (wrapped commands, subcommands, `-exec`).

use std::collections::HashMap;

use serde::Serialize;

use crate::knowledge::{CommandRules, Knowledge, Override};
use crate::page::{ArgPolicy, OptSpec, Page, ZoneKind};
use crate::shell::{Span, Word};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    High,
    Medium,
    Low,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchKind {
    Option,
    OptionArg,
    Operand,
    Subcommand,
    EndOfOptions,
    Stdin,
    Assignment,
}

/// Index of a paragraph within a page: `zones[zone].paragraphs[para]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParaRef {
    pub zone: usize,
    pub para: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub span: Span,
    pub kind: MatchKind,
    /// None means no paragraph applies (shell-level meaning or unknown).
    pub target: Option<ParaRef>,
    pub confidence: Confidence,
    /// Short label from an operand pattern (`symbolic mode`).
    pub label: Option<String>,
}

#[derive(Debug, Default)]
pub struct MatchResult {
    pub matches: Vec<Match>,
    /// Index into `args` where a wrapped command starts.
    pub wrapped_at: Option<usize>,
    /// Index into `args` of a subcommand that routes to another page.
    pub subcommand_at: Option<usize>,
    /// `[start, end)` arg ranges that form commands after `-exec`-style options.
    pub exec_ranges: Vec<(usize, usize)>,
}

struct Loc {
    r: ParaRef,
    spec: OptSpec,
}

struct Index {
    locs: Vec<Loc>,
    shorts: HashMap<char, usize>,
    longs: HashMap<String, usize>,
    /// Bare-word tags (subcommands, BSD ps letters).
    bare: HashMap<String, usize>,
    fallback: Option<ParaRef>,
}

impl Index {
    fn build(
        page: &Page,
        rules: &CommandRules,
        knowledge: &Knowledge,
        command: &str,
        enrichment: &[Override],
    ) -> Self {
        let mut idx = Index {
            locs: Vec::new(),
            shorts: HashMap::new(),
            longs: HashMap::new(),
            bare: HashMap::new(),
            fallback: None,
        };
        let overrides: Vec<_> = knowledge.overrides_for(command).collect();
        let bare_zone = rules.subcommand_zone_kind();
        for (zi, zone) in page.zones.iter().enumerate() {
            let preferred = zone.kind == ZoneKind::Options;
            for (pi, para) in zone.paragraphs.iter().enumerate() {
                let r = ParaRef { zone: zi, para: pi };
                if let Some(spec) = &para.option {
                    let mut spec = spec.clone();
                    for o in &overrides {
                        if spec.spellings().any(|s| s == o.option) {
                            spec.arg_policy = o.arg_policy;
                        }
                    }
                    // Enrichment (fish completions) only fills in a missing argument.
                    if spec.arg_policy == ArgPolicy::None {
                        for o in enrichment {
                            if spec.spellings().any(|s| s == o.option) {
                                spec.arg_policy = o.arg_policy;
                            }
                        }
                    }
                    let loc_id = idx.locs.len();
                    for s in &spec.shorts {
                        let c = s.chars().nth(1).expect("invariant: shorts are `-x`");
                        insert_pref(&mut idx.shorts, c, loc_id, preferred, &idx.locs, page);
                    }
                    for l in &spec.longs {
                        insert_pref(
                            &mut idx.longs,
                            l.clone(),
                            loc_id,
                            preferred,
                            &idx.locs,
                            page,
                        );
                    }
                    idx.locs.push(Loc { r, spec });
                    continue;
                }
                let Some(tag) = &para.tag else {
                    continue;
                };
                let wants_bare =
                    bare_zone == Some(zone.kind) || (rules.bare_shorts && tag.trim().len() == 1);
                if !wants_bare {
                    continue;
                }
                let Some(word) = tag.split_whitespace().next() else {
                    continue;
                };
                let word = word.trim_end_matches(',');
                if !word
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                {
                    continue;
                }
                let loc_id = idx.locs.len();
                idx.locs.push(Loc {
                    r,
                    spec: OptSpec {
                        shorts: Vec::new(),
                        longs: vec![word.to_string()],
                        arg_policy: ArgPolicy::None,
                        arg_name: None,
                    },
                });
                idx.bare.entry(word.to_string()).or_insert(loc_id);
            }
        }
        idx.fallback = fallback_paragraph(page);
        idx
    }
}

fn insert_pref<K: std::hash::Hash + Eq>(
    map: &mut HashMap<K, usize>,
    key: K,
    loc_id: usize,
    preferred: bool,
    locs: &[Loc],
    page: &Page,
) {
    match map.get(&key) {
        None => {
            map.insert(key, loc_id);
        }
        Some(&existing) => {
            let existing_zone = page.zones[locs[existing].r.zone].kind;
            if preferred && existing_zone != ZoneKind::Options {
                map.insert(key, loc_id);
            }
        }
    }
}

/// Where unmatched words point: SYNOPSIS, else DESCRIPTION, else anything.
pub fn fallback_paragraph(page: &Page) -> Option<ParaRef> {
    for kind in [ZoneKind::Synopsis, ZoneKind::Description] {
        if let Some((zi, z)) = page
            .zones
            .iter()
            .enumerate()
            .find(|(_, z)| z.kind == kind && !z.paragraphs.is_empty())
        {
            let _ = z;
            return Some(ParaRef { zone: zi, para: 0 });
        }
    }
    page.zones
        .iter()
        .enumerate()
        .find(|(_, z)| !z.paragraphs.is_empty())
        .map(|(zi, _)| ParaRef { zone: zi, para: 0 })
}

/// A paragraph in zones of `kind` whose tag starts with `word` (bash
/// builtins in bash(1), subcommands in systemctl(1)).
pub fn find_bare(page: &Page, kind: ZoneKind, word: &str) -> Option<ParaRef> {
    page.zones.iter().enumerate().find_map(|(zi, z)| {
        if z.kind != kind {
            return None;
        }
        z.paragraphs
            .iter()
            .position(|p| {
                p.tag.as_deref().is_some_and(|t| {
                    t.split(", ")
                        .filter_map(|part| part.split_whitespace().next())
                        .any(|first| first == word)
                })
            })
            .map(|pi| ParaRef { zone: zi, para: pi })
    })
}

/// The NAME paragraph, for the command word itself.
pub fn name_paragraph(page: &Page) -> Option<ParaRef> {
    page.zones
        .iter()
        .enumerate()
        .find(|(_, z)| z.kind == ZoneKind::Name && !z.paragraphs.is_empty())
        .map(|(zi, _)| ParaRef { zone: zi, para: 0 })
        .or_else(|| fallback_paragraph(page))
}

/// `enrichment` holds argument policies mined from elsewhere (fish
/// completions); they apply only where the page gives none.
pub fn match_args(
    input: &str,
    page: &Page,
    command: &str,
    args: &[Word],
    knowledge: &Knowledge,
    enrichment: &[Override],
) -> MatchResult {
    let default_rules = CommandRules::default();
    let rules = knowledge.rules(command).unwrap_or(&default_rules);
    match_args_with_rules(input, page, command, args, knowledge, rules, enrichment)
}

/// Like [`match_args`] with explicit rules (used to disable routing).
pub fn match_args_with_rules(
    input: &str,
    page: &Page,
    command: &str,
    args: &[Word],
    knowledge: &Knowledge,
    rules: &CommandRules,
    enrichment: &[Override],
) -> MatchResult {
    let regexes = knowledge.operand_regexes(command);
    let idx = Index::build(page, rules, knowledge, command, enrichment);
    let mut m = Matcher {
        input,
        page,
        rules,
        regexes,
        idx,
        result: MatchResult::default(),
    };
    m.run(args);
    m.result
}

struct Matcher<'a> {
    input: &'a str,
    page: &'a Page,
    rules: &'a CommandRules,
    regexes: &'a [regex::Regex],
    idx: Index,
    result: MatchResult,
}

impl Matcher<'_> {
    fn push(
        &mut self,
        span: Span,
        kind: MatchKind,
        target: Option<ParaRef>,
        confidence: Confidence,
    ) {
        self.result.matches.push(Match {
            span,
            kind,
            target,
            confidence,
            label: None,
        });
    }

    fn unknown_option(&mut self, span: Span) {
        let fb = self.idx.fallback;
        self.push(span, MatchKind::Option, fb, Confidence::Low);
    }

    fn run(&mut self, args: &[Word]) {
        let mut i = 0;
        let mut end_of_options = false;
        let mut operands_seen = 0usize;
        while i < args.len() {
            let w = &args[i];
            let v = w.value.as_str();
            if !end_of_options {
                if v == "--" {
                    let target = self.idx.longs.get("--").map(|&l| self.idx.locs[l].r);
                    self.push(w.span, MatchKind::EndOfOptions, target, Confidence::High);
                    end_of_options = true;
                    i += 1;
                    continue;
                }
                if v == "-" {
                    self.push(w.span, MatchKind::Stdin, None, Confidence::High);
                    i += 1;
                    continue;
                }
                if self.rules.exec_options.iter().any(|o| o == v) {
                    i = self.exec_option(args, i);
                    continue;
                }
                if v.starts_with("--") && v.len() > 2 {
                    i = self.long_option(args, i);
                    continue;
                }
                if v.starts_with('-') && v.len() > 1 {
                    if self.whole_word_option(v).is_some() {
                        i = self.long_option(args, i);
                    } else {
                        i = self.short_group(args, i, 1);
                    }
                    continue;
                }
                if v.starts_with('+') && v.len() > 1 && self.idx.longs.contains_key(v) {
                    i = self.long_option(args, i);
                    continue;
                }
                if let Some(eq) = v.find('=') {
                    let key = format!("{}=", &v[..eq]);
                    if let Some(&l) = self.idx.longs.get(&key) {
                        let r = self.idx.locs[l].r;
                        self.push(w.span, MatchKind::Option, Some(r), Confidence::High);
                        i += 1;
                        continue;
                    }
                }
            }
            // Operands.
            if self.rules.legacy_bundle
                && i == 0
                && !end_of_options
                && v.chars().all(|c| c.is_ascii_alphabetic())
                && v.chars().all(|c| self.idx.shorts.contains_key(&c))
            {
                i = self.short_group(args, i, 0);
                continue;
            }
            if self.rules.bare_shorts
                && !end_of_options
                && !v.is_empty()
                && v.chars()
                    .all(|c| self.idx.bare.contains_key(&c.to_string()))
            {
                self.bare_group(w);
                i += 1;
                continue;
            }
            if self.rules.skip_assignments && is_assignment(v) {
                self.push(w.span, MatchKind::Assignment, None, Confidence::High);
                i += 1;
                continue;
            }
            if self.rules.wraps && operands_seen >= self.rules.operands_before_command {
                self.result.wrapped_at = Some(i);
                return;
            }
            if self.rules.subcommand_page.is_some() && operands_seen == 0 {
                self.result.subcommand_at = Some(i);
                return;
            }
            if self.rules.subcommand_zone.is_some() && operands_seen == 0 {
                if let Some(&l) = self.idx.bare.get(v) {
                    let r = self.idx.locs[l].r;
                    self.push(w.span, MatchKind::Subcommand, Some(r), Confidence::High);
                    operands_seen += 1;
                    i += 1;
                    continue;
                }
            }
            self.operand(w);
            operands_seen += 1;
            i += 1;
        }
    }

    fn operand(&mut self, w: &Word) {
        let v = w.value.as_str();
        for (pat, re) in self.rules.operand_patterns.iter().zip(self.regexes) {
            if !re.is_match(v) {
                continue;
            }
            let Some(kind) = ZoneKind::parse(&pat.zone) else {
                continue;
            };
            let found = self.page.zones.iter().enumerate().find_map(|(zi, z)| {
                if z.kind != kind {
                    return None;
                }
                z.paragraphs
                    .iter()
                    .position(|p| {
                        p.text.contains(&pat.contains)
                            || p.tag.as_deref().is_some_and(|t| t.contains(&pat.contains))
                    })
                    .map(|pi| ParaRef { zone: zi, para: pi })
            });
            if let Some(r) = found {
                self.result.matches.push(Match {
                    span: w.span,
                    kind: MatchKind::Operand,
                    target: Some(r),
                    confidence: Confidence::Medium,
                    label: Some(pat.label.clone()),
                });
                return;
            }
        }
        let fb = self.idx.fallback;
        self.push(w.span, MatchKind::Operand, fb, Confidence::Low);
    }

    /// `-exec cmd args ;` — mark the option and terminator, record the range.
    fn exec_option(&mut self, args: &[Word], i: usize) -> usize {
        let w = &args[i];
        let target = self.whole_word_option(&w.value).map(|l| self.idx.locs[l].r);
        let conf = if target.is_some() {
            Confidence::High
        } else {
            Confidence::Low
        };
        let target = target.or(self.idx.fallback);
        self.push(w.span, MatchKind::Option, target, conf);
        let start = i + 1;
        let terminator = (start..args.len()).find(|&j| {
            self.rules
                .exec_terminators
                .iter()
                .any(|t| t == &args[j].value)
        });
        match terminator {
            Some(j) => {
                self.result.exec_ranges.push((start, j));
                self.push(args[j].span, MatchKind::OptionArg, target, conf);
                j + 1
            }
            None => {
                self.result.exec_ranges.push((start, args.len()));
                args.len()
            }
        }
    }

    fn whole_word_option(&self, v: &str) -> Option<usize> {
        let name = v.split('=').next().unwrap_or(v);
        self.idx.longs.get(name).copied()
    }

    /// `--opt`, `--opt=val`, `--opt val`, abbreviations, and single-dash
    /// long options such as `-name`.
    fn long_option(&mut self, args: &[Word], i: usize) -> usize {
        let w = &args[i];
        let v = w.value.as_str();
        let (name, inline_value) = match v.find('=') {
            Some(eq) => (&v[..eq], Some(&v[eq + 1..])),
            None => (v, None),
        };
        let (loc_id, confidence) = match self.idx.longs.get(name) {
            Some(&l) => (l, Confidence::High),
            None => match self.abbreviation(name) {
                Some(l) => (l, Confidence::Medium),
                None => {
                    self.unknown_option(w.span);
                    return i + 1;
                }
            },
        };
        let r = self.idx.locs[loc_id].r;
        let policy = self.idx.locs[loc_id].spec.arg_policy;
        self.push(w.span, MatchKind::Option, Some(r), confidence);
        if inline_value.is_none() && policy == ArgPolicy::Required && i + 1 < args.len() {
            self.push(args[i + 1].span, MatchKind::OptionArg, Some(r), confidence);
            return i + 2;
        }
        i + 1
    }

    /// Unique prefix among double-dash long options.
    fn abbreviation(&self, name: &str) -> Option<usize> {
        if !name.starts_with("--") || name.len() < 4 {
            return None;
        }
        let mut found: Option<usize> = None;
        for (long, &l) in &self.idx.longs {
            if long.starts_with(name) {
                match found {
                    Some(f) if f != l => return None,
                    _ => found = Some(l),
                }
            }
        }
        found
    }

    /// `-xzvf`: one span per letter; the last letter may take an argument.
    /// `skip` is 1 for a leading dash, 0 for a legacy bundle.
    fn short_group(&mut self, args: &[Word], i: usize, skip: usize) -> usize {
        let w = &args[i];
        let v = w.value.as_str();
        let raw = &self.input[w.span.start..w.span.end];
        let per_char = raw == v && v.is_ascii();
        let letters: Vec<char> = v.chars().skip(skip).collect();
        let base_conf = if skip == 0 {
            Confidence::Medium
        } else {
            Confidence::High
        };
        let mut next = i + 1;
        for (k, c) in letters.iter().enumerate() {
            let span = if per_char {
                let start = w.span.start + skip + k;
                Span {
                    start: if k == 0 { w.span.start } else { start },
                    end: start + 1,
                }
            } else {
                w.span
            };
            let Some(&l) = self.idx.shorts.get(c) else {
                self.unknown_option(span);
                continue;
            };
            let r = self.idx.locs[l].r;
            let policy = self.idx.locs[l].spec.arg_policy;
            self.push(span, MatchKind::Option, Some(r), base_conf);
            let rest_len = letters.len() - k - 1;
            match policy {
                ArgPolicy::Required | ArgPolicy::Optional if rest_len > 0 => {
                    let rest_span = if per_char {
                        Span {
                            start: w.span.start + skip + k + 1,
                            end: w.span.end,
                        }
                    } else {
                        w.span
                    };
                    self.push(rest_span, MatchKind::OptionArg, Some(r), base_conf);
                    break;
                }
                ArgPolicy::Required if i + 1 < args.len() => {
                    self.push(args[i + 1].span, MatchKind::OptionArg, Some(r), base_conf);
                    next = i + 2;
                    break;
                }
                _ => {}
            }
        }
        next
    }

    /// BSD ps style `aux`: each letter is a bare tag.
    fn bare_group(&mut self, w: &Word) {
        let raw = &self.input[w.span.start..w.span.end];
        let per_char = raw == w.value && w.value.is_ascii();
        for (k, c) in w.value.chars().enumerate() {
            let span = if per_char {
                Span {
                    start: w.span.start + k,
                    end: w.span.start + k + 1,
                }
            } else {
                w.span
            };
            let l = self.idx.bare[&c.to_string()];
            let r = self.idx.locs[l].r;
            self.push(span, MatchKind::Option, Some(r), Confidence::Medium);
        }
    }
}

fn is_assignment(v: &str) -> bool {
    let Some(eq) = v.find('=') else {
        return false;
    };
    let name = &v[..eq];
    !name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}
