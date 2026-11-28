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
    /// Keys inside option arguments to explain from another page.
    pub key_lookups: Vec<KeyLookup>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyLookup {
    pub page: String,
    pub span: Span,
    pub key: String,
}

struct Loc {
    r: ParaRef,
    spec: OptSpec,
    /// The argument policy came from enrichment, not from the page.
    enriched: bool,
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
                    let mut enriched = false;
                    if spec.arg_policy == ArgPolicy::None {
                        for o in enrichment {
                            if spec.spellings().any(|s| s == o.option) {
                                spec.arg_policy = o.arg_policy;
                                enriched = true;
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
                    idx.locs.push(Loc { r, spec, enriched });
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
                    enriched: false,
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

/// A tagged paragraph anywhere in the page whose tag starts with `word`,
/// compared case-insensitively (ssh_config keys are case-insensitive).
pub fn find_tag_any(page: &Page, word: &str) -> Option<ParaRef> {
    let mut loose = None;
    for (zi, z) in page.zones.iter().enumerate() {
        for (pi, p) in z.paragraphs.iter().enumerate() {
            let Some(first) = p.tag.as_deref().and_then(|t| t.split_whitespace().next()) else {
                continue;
            };
            let first = first.trim_end_matches([',', '=']);
            if first == word {
                return Some(ParaRef { zone: zi, para: pi });
            }
            if loose.is_none() && first.eq_ignore_ascii_case(word) {
                loose = Some(ParaRef { zone: zi, para: pi });
            }
        }
    }
    loose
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

    /// If `loc_id`'s option has an argument lookup rule, split the argument
    /// text into `Key[=value]` items and record each key's span.
    fn record_key_lookups(&mut self, loc_id: usize, arg_span: Span) {
        let spec = &self.idx.locs[loc_id].spec;
        let Some(rule) = self
            .rules
            .arg_lookups
            .iter()
            .find(|l| spec.spellings().any(|s| s == l.option))
        else {
            return;
        };
        let text = &self.input[arg_span.start..arg_span.end];
        let mut pos = arg_span.start;
        for item in text.split(rule.separator.as_str()) {
            let key_len = item.find('=').unwrap_or(item.len());
            let key = item[..key_len].trim();
            if !key.is_empty()
                && key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
            {
                let start = pos + item.len() - item.trim_start().len();
                self.result.key_lookups.push(KeyLookup {
                    page: rule.page.clone(),
                    span: Span {
                        start,
                        end: start + key.len(),
                    },
                    key: key.to_string(),
                });
            }
            pos += item.len() + rule.separator.len();
        }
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
                // `--` and `-` were handled above, so any remaining word
                // starting with a dash has an option name after it.
                if v.starts_with("--") {
                    i = self.long_option(args, i);
                    continue;
                }
                if v.starts_with('-') {
                    if self.whole_word_option(v).is_some() {
                        i = self.long_option(args, i);
                    } else {
                        i = self.short_group(args, i, 1);
                    }
                    continue;
                }
                // `+x` style options (documented with a plus) are in `longs`.
                if self.idx.longs.contains_key(v) {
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
        if let Some(value) = inline_value {
            let raw = &self.input[w.span.start..w.span.end];
            if raw == v {
                let start = w.span.end - value.len();
                self.record_key_lookups(
                    loc_id,
                    Span {
                        start,
                        end: w.span.end,
                    },
                );
            }
            return i + 1;
        }
        if policy == ArgPolicy::Required && i + 1 < args.len() {
            self.push(args[i + 1].span, MatchKind::OptionArg, Some(r), confidence);
            self.record_key_lookups_for_word(loc_id, &args[i + 1]);
            return i + 2;
        }
        i + 1
    }

    /// Lookups need byte offsets into the input, so only unquoted words qualify.
    fn record_key_lookups_for_word(&mut self, loc_id: usize, w: &Word) {
        if self.input[w.span.start..w.span.end] == w.value {
            self.record_key_lookups(loc_id, w.span);
        }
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
            // The page documents no argument and the rest are all options:
            // `arp -an` is `-a -n`, whatever the fish completion claims.
            if self.idx.locs[l].enriched
                && rest_len > 0
                && letters[k + 1..]
                    .iter()
                    .all(|c| self.idx.shorts.contains_key(c))
            {
                continue;
            }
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
                    if per_char {
                        self.record_key_lookups(l, rest_span);
                    }
                    break;
                }
                ArgPolicy::Required if i + 1 < args.len() => {
                    self.push(args[i + 1].span, MatchKind::OptionArg, Some(r), base_conf);
                    self.record_key_lookups_for_word(l, &args[i + 1]);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::{Paragraph, Zone};

    fn opt(spelling: &str, policy: ArgPolicy) -> Paragraph {
        let spec = crate::optspec::parse_tag(spelling).expect("test tags parse");
        let _ = policy;
        Paragraph {
            tag: Some(spelling.to_string()),
            text: format!("about {spelling}"),
            option: Some(spec),
        }
    }

    fn zone(kind: ZoneKind, title: &str, paragraphs: Vec<Paragraph>) -> Zone {
        Zone {
            kind,
            title: title.into(),
            paragraphs,
        }
    }

    fn prose(text: &str) -> Paragraph {
        Paragraph {
            tag: None,
            text: text.into(),
            option: None,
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

    fn run(page: &Page, command: &str, input: &str) -> MatchResult {
        let knowledge = Knowledge::builtin().expect("knowledge");
        let args = words(input);
        match_args(input, page, command, &args, &knowledge, &[])
    }

    fn run_with(page: &Page, command: &str, input: &str, toml: &str) -> MatchResult {
        let knowledge = Knowledge::from_toml(toml, "").expect("test knowledge");
        let args = words(input);
        match_args(input, page, command, &args, &knowledge, &[])
    }

    fn zone_of(m: &Match) -> usize {
        m.target.expect("match has a target").zone
    }

    #[test]
    fn options_zone_wins_over_an_earlier_mention_of_the_same_spelling() {
        let page = Page {
            name: "t".into(),
            section: "1".into(),
            zones: vec![
                zone(
                    ZoneKind::Description,
                    "DESCRIPTION",
                    vec![opt("-x", ArgPolicy::None)],
                ),
                zone(
                    ZoneKind::Options,
                    "OPTIONS",
                    vec![opt("-x", ArgPolicy::None)],
                ),
                zone(ZoneKind::Other, "NOTES", vec![opt("-x", ArgPolicy::None)]),
            ],
        };
        let r = run(&page, "t", "-x");
        assert_eq!(
            zone_of(&r.matches[0]),
            1,
            "the OPTIONS zone paragraph is preferred"
        );
        // Without an OPTIONS zone the first mention wins.
        let mut page2 = page.clone();
        page2.zones.remove(1);
        let r = run(&page2, "t", "-x");
        assert_eq!(zone_of(&r.matches[0]), 0);
    }

    #[test]
    fn unknown_options_fall_back_to_the_synopsis_at_low_confidence() {
        let page = Page {
            name: "t".into(),
            section: "1".into(),
            zones: vec![
                zone(ZoneKind::Name, "NAME", vec![prose("t - test")]),
                zone(ZoneKind::Synopsis, "SYNOPSIS", vec![prose("t [-a] FILE")]),
                zone(
                    ZoneKind::Options,
                    "OPTIONS",
                    vec![opt("-a", ArgPolicy::None)],
                ),
            ],
        };
        let r = run(&page, "t", "-q --nope=1 -aq");
        let kinds: Vec<(MatchKind, Confidence, usize)> = r
            .matches
            .iter()
            .map(|m| (m.kind, m.confidence, zone_of(m)))
            .collect();
        assert_eq!(
            kinds,
            vec![
                (MatchKind::Option, Confidence::Low, 1),
                (MatchKind::Option, Confidence::Low, 1),
                (MatchKind::Option, Confidence::High, 2),
                (MatchKind::Option, Confidence::Low, 1),
            ]
        );
    }

    #[test]
    fn fallback_skips_empty_zones_and_name_falls_back_too() {
        let page = Page {
            name: "t".into(),
            section: "1".into(),
            zones: vec![
                zone(ZoneKind::Synopsis, "SYNOPSIS", vec![]),
                zone(ZoneKind::Description, "DESCRIPTION", vec![prose("body")]),
            ],
        };
        assert_eq!(
            fallback_paragraph(&page),
            Some(ParaRef { zone: 1, para: 0 })
        );
        assert_eq!(
            name_paragraph(&page),
            Some(ParaRef { zone: 1, para: 0 }),
            "no NAME zone: use the fallback"
        );
        let empty = Page {
            name: "t".into(),
            section: "1".into(),
            zones: vec![zone(ZoneKind::Name, "NAME", vec![])],
        };
        assert_eq!(name_paragraph(&empty), None);
    }

    #[test]
    fn bare_shorts_only_index_single_letter_tags_made_of_word_characters() {
        let page = Page {
            name: "ps".into(),
            section: "1".into(),
            zones: vec![zone(
                ZoneKind::Other,
                "SELECTION",
                vec![
                    Paragraph {
                        tag: Some("a".into()),
                        text: "all with tty".into(),
                        option: None,
                    },
                    Paragraph {
                        tag: Some("ux".into()),
                        text: "not a single letter".into(),
                        option: None,
                    },
                    Paragraph {
                        tag: Some("*".into()),
                        text: "punctuation".into(),
                        option: None,
                    },
                ],
            )],
        };
        let r = run(&page, "ps", "a aux *");
        let kinds: Vec<(MatchKind, Confidence)> =
            r.matches.iter().map(|m| (m.kind, m.confidence)).collect();
        assert_eq!(
            kinds,
            vec![
                (MatchKind::Option, Confidence::Medium),
                (MatchKind::Operand, Confidence::Low),
                (MatchKind::Operand, Confidence::Low),
            ],
            "only `a` is a bare tag; `aux` has unknown letters and `*` is not a word"
        );
    }

    #[test]
    fn key_value_arguments_record_lookups_with_key_spans() {
        let page = Page {
            name: "ssh".into(),
            section: "1".into(),
            zones: vec![zone(
                ZoneKind::Options,
                "OPTIONS",
                vec![opt("-o option", ArgPolicy::Required)],
            )],
        };
        let toml = "[commands.ssh]\narg_lookups = [{ option = \"-o\", page = \"ssh_config\" }]\n";
        let input = "-o StrictHostKeyChecking=no,Port=22 -oUser=me";
        let r = run_with(&page, "ssh", input, toml);
        let keys: Vec<(&str, &str)> = r
            .key_lookups
            .iter()
            .map(|k| (k.key.as_str(), &input[k.span.start..k.span.end]))
            .collect();
        assert_eq!(
            keys,
            vec![
                ("StrictHostKeyChecking", "StrictHostKeyChecking"),
                ("Port", "Port"),
                ("User", "User")
            ]
        );
        assert!(r.key_lookups.iter().all(|k| k.page == "ssh_config"));
    }

    #[test]
    fn enriched_argument_does_not_swallow_a_cluster_of_known_options() {
        let page = Page {
            name: "t".into(),
            section: "1".into(),
            zones: vec![zone(
                ZoneKind::Options,
                "OPTIONS",
                vec![opt("-a", ArgPolicy::None), opt("-n", ArgPolicy::None)],
            )],
        };
        let enrichment = [Override {
            command: "t".into(),
            option: "-a".into(),
            arg_policy: ArgPolicy::Required,
        }];
        let kinds = |input: &str| -> Vec<MatchKind> {
            let knowledge = Knowledge::builtin().expect("knowledge");
            match_args(input, &page, "t", &words(input), &knowledge, &enrichment)
                .matches
                .iter()
                .map(|m| m.kind)
                .collect()
        };
        assert_eq!(kinds("-an"), [MatchKind::Option, MatchKind::Option]);
        assert_eq!(
            kinds("-ax"),
            [MatchKind::Option, MatchKind::OptionArg],
            "x is no option, so it is the argument"
        );
        assert_eq!(kinds("-a h"), [MatchKind::Option, MatchKind::OptionArg]);
    }

    #[test]
    fn knowledge_overrides_change_the_argument_policy() {
        let page = Page {
            name: "t".into(),
            section: "1".into(),
            zones: vec![zone(
                ZoneKind::Options,
                "OPTIONS",
                vec![opt("-n, --num", ArgPolicy::None)],
            )],
        };
        let r = run(&page, "t", "-n 5");
        assert_eq!(
            r.matches[1].kind,
            MatchKind::Operand,
            "without an override -n takes nothing"
        );
        let toml =
            "[[overrides]]\ncommand = \"t\"\noption = \"--num\"\narg_policy = \"required\"\n";
        let r = run_with(&page, "t", "-n 5", toml);
        assert_eq!(
            r.matches[1].kind,
            MatchKind::OptionArg,
            "the override makes 5 the argument of -n"
        );
        let r = run_with(
            &page,
            "t",
            "-n 5",
            "[[overrides]]\ncommand = \"other\"\noption = \"--num\"\narg_policy = \"required\"\n",
        );
        assert_eq!(
            r.matches[1].kind,
            MatchKind::Operand,
            "overrides are per command"
        );
        let r = run_with(
            &page,
            "t",
            "-n 5",
            "[[overrides]]\ncommand = \"t\"\noption = \"-q\"\narg_policy = \"required\"\n",
        );
        assert_eq!(
            r.matches[1].kind,
            MatchKind::Operand,
            "an override for another spelling leaves -n alone"
        );
    }

    #[test]
    fn subcommand_zone_indexes_multi_letter_tags_with_dashes() {
        let page = Page {
            name: "ctl".into(),
            section: "1".into(),
            zones: vec![zone(
                ZoneKind::Commands,
                "COMMANDS",
                vec![
                    Paragraph {
                        tag: Some("daemon-reload".into()),
                        text: "reload".into(),
                        option: None,
                    },
                    Paragraph {
                        tag: Some("start PATTERN...".into()),
                        text: "start".into(),
                        option: None,
                    },
                    Paragraph {
                        tag: Some("a/b".into()),
                        text: "not a word".into(),
                        option: None,
                    },
                ],
            )],
        };
        let toml = "[commands.ctl]\nsubcommand_zone = \"commands\"\n";
        let r = run_with(&page, "ctl", "daemon-reload", toml);
        assert_eq!(
            (r.matches[0].kind, r.matches[0].target),
            (MatchKind::Subcommand, Some(ParaRef { zone: 0, para: 0 }))
        );
        let r = run_with(&page, "ctl", "start", toml);
        assert_eq!(r.matches[0].kind, MatchKind::Subcommand);
        let r = run_with(&page, "ctl", "a/b", toml);
        assert_eq!(
            r.matches[0].kind,
            MatchKind::Operand,
            "tags with punctuation are not subcommands"
        );
        let r = run_with(
            &page,
            "ctl",
            "start",
            "[commands.ctl]\nbare_shorts = true\n",
        );
        assert_eq!(
            r.matches[0].kind,
            MatchKind::Operand,
            "bare_shorts alone only indexes single letters"
        );
        // A single-letter tag outside the subcommand zone is not a subcommand.
        let mut page = page;
        page.zones.push(zone(
            ZoneKind::Other,
            "NOTES",
            vec![Paragraph {
                tag: Some("x".into()),
                text: "a note".into(),
                option: None,
            }],
        ));
        let r = run_with(&page, "ctl", "x", toml);
        assert_eq!(
            r.matches[0].kind,
            MatchKind::Operand,
            "only the configured zone supplies subcommands"
        );
    }

    #[test]
    fn tag_lookup_prefers_exact_case_and_keeps_the_first_loose_match() {
        let tagged = |t: &str| Paragraph {
            tag: Some(t.into()),
            text: t.into(),
            option: None,
        };
        let page = Page {
            name: "cfg".into(),
            section: "5".into(),
            zones: vec![zone(
                ZoneKind::Description,
                "DESCRIPTION",
                vec![tagged("port"), tagged("PORT"), tagged("Port")],
            )],
        };
        assert_eq!(
            find_tag_any(&page, "Port"),
            Some(ParaRef { zone: 0, para: 2 }),
            "exact case wins"
        );
        assert_eq!(
            find_tag_any(&page, "pOrT"),
            Some(ParaRef { zone: 0, para: 0 }),
            "first loose match otherwise"
        );
        assert_eq!(find_tag_any(&page, "user"), None);
    }

    #[test]
    fn key_lookups_skip_empty_and_punctuated_keys() {
        let page = Page {
            name: "ssh".into(),
            section: "1".into(),
            zones: vec![zone(
                ZoneKind::Options,
                "OPTIONS",
                vec![opt("-o option", ArgPolicy::Required)],
            )],
        };
        let toml = "[commands.ssh]\narg_lookups = [{ option = \"-o\", page = \"ssh_config\" }]\n";
        let r = run_with(&page, "ssh", "-o =x -o a/b=1 -o Port=22", toml);
        let keys: Vec<&str> = r.key_lookups.iter().map(|k| k.key.as_str()).collect();
        assert_eq!(keys, ["Port"]);
    }

    #[test]
    fn end_of_options_is_matched_once_and_turns_the_rest_into_operands() {
        let page = Page {
            name: "t".into(),
            section: "1".into(),
            zones: vec![
                zone(ZoneKind::Synopsis, "SYNOPSIS", vec![prose("t [-a] FILE")]),
                zone(
                    ZoneKind::Options,
                    "OPTIONS",
                    vec![opt("-a", ArgPolicy::None)],
                ),
            ],
        };
        let r = run(&page, "t", "-a -- -a -");
        let kinds: Vec<MatchKind> = r.matches.iter().map(|m| m.kind).collect();
        assert_eq!(
            kinds,
            vec![
                MatchKind::Option,
                MatchKind::EndOfOptions,
                MatchKind::Operand,
                MatchKind::Operand
            ],
            "one match per word; after `--` even `-a` and `-` are operands"
        );
    }

    #[test]
    fn legacy_bundles_need_the_rule_and_the_first_position() {
        let page = Page {
            name: "t".into(),
            section: "1".into(),
            zones: vec![
                zone(ZoneKind::Synopsis, "SYNOPSIS", vec![prose("t [-ab] FILE")]),
                zone(
                    ZoneKind::Options,
                    "OPTIONS",
                    vec![opt("-a", ArgPolicy::None), opt("-b", ArgPolicy::None)],
                ),
            ],
        };
        let r = run(&page, "t", "ab file");
        assert_eq!(
            r.matches.iter().map(|m| m.kind).collect::<Vec<_>>(),
            vec![MatchKind::Operand, MatchKind::Operand],
            "without legacy_bundle, `ab` is an operand"
        );
        let toml = "[commands.t]\nlegacy_bundle = true\n";
        let r = run_with(&page, "t", "ab file", toml);
        assert_eq!(
            r.matches.iter().map(|m| m.kind).collect::<Vec<_>>(),
            vec![MatchKind::Option, MatchKind::Option, MatchKind::Operand],
            "with the rule the first word expands to -a -b"
        );
        let r = run_with(&page, "t", "file ab", toml);
        assert_eq!(
            r.matches.iter().map(|m| m.kind).collect::<Vec<_>>(),
            vec![MatchKind::Operand, MatchKind::Operand],
            "only the first word can be a bundle"
        );
    }

    #[test]
    fn only_the_first_operand_can_be_a_subcommand() {
        let tagged = |t: &str| Paragraph {
            tag: Some(t.into()),
            text: t.into(),
            option: None,
        };
        let page = Page {
            name: "ctl".into(),
            section: "1".into(),
            zones: vec![
                zone(ZoneKind::Synopsis, "SYNOPSIS", vec![prose("ctl COMMAND")]),
                zone(
                    ZoneKind::Commands,
                    "COMMANDS",
                    vec![tagged("start"), tagged("stop")],
                ),
            ],
        };
        let toml = "[commands.ctl]\nsubcommand_zone = \"commands\"\n";
        let r = run_with(&page, "ctl", "start stop", toml);
        assert_eq!(
            r.matches.iter().map(|m| m.kind).collect::<Vec<_>>(),
            vec![MatchKind::Subcommand, MatchKind::Operand],
            "`stop` after the subcommand is an ordinary operand"
        );
    }

    #[test]
    fn long_option_abbreviations_must_be_unique_and_at_least_four_chars() {
        let page = Page {
            name: "t".into(),
            section: "1".into(),
            zones: vec![
                zone(ZoneKind::Synopsis, "SYNOPSIS", vec![prose("t [OPTION]")]),
                zone(
                    ZoneKind::Options,
                    "OPTIONS",
                    vec![
                        opt("--verbose", ArgPolicy::None),
                        opt("--version", ArgPolicy::None),
                        opt("--gzip, --gunzip", ArgPolicy::None),
                        opt("--abc", ArgPolicy::None),
                    ],
                ),
            ],
        };
        let conf = |input: &str| {
            let r = run(&page, "t", input);
            (r.matches[0].confidence, zone_of(&r.matches[0]))
        };
        assert_eq!(
            conf("--verb"),
            (Confidence::Medium, 1),
            "unique prefix resolves"
        );
        assert_eq!(
            conf("--ver"),
            (Confidence::Low, 0),
            "ambiguous prefix falls back"
        );
        assert_eq!(
            conf("--g"),
            (Confidence::Low, 0),
            "prefixes shorter than four characters are not abbreviations"
        );
        assert_eq!(
            conf("--gu"),
            (Confidence::Medium, 1),
            "four characters and unique"
        );
        assert_eq!(conf("--gunz"), (Confidence::Medium, 1));
        assert_eq!(
            conf("--ab"),
            (Confidence::Medium, 1),
            "four characters is the minimum"
        );
        // Two spellings of one option sharing a prefix are not ambiguous.
        let mut page2 = page.clone();
        page2.zones[1].paragraphs = vec![opt("--gzip, --gz", ArgPolicy::None)];
        let r = run(&page2, "t", "--gz");
        assert_eq!(r.matches[0].confidence, Confidence::High, "exact spelling");
        let r = run(&page2, "t", "--gzi");
        assert_eq!(
            r.matches[0].confidence,
            Confidence::Medium,
            "prefix of one spelling of one option"
        );
        page2.zones[1].paragraphs = vec![opt("--gzip, --gzoo", ArgPolicy::None)];
        let r = run(&page2, "t", "--gz");
        assert_eq!(
            (r.matches[0].confidence, zone_of(&r.matches[0])),
            (Confidence::Medium, 1),
            "a prefix of two spellings of the same option is not ambiguous"
        );
    }

    fn simple_page(options: &[&str]) -> Page {
        Page {
            name: "t".into(),
            section: "1".into(),
            zones: vec![
                zone(
                    ZoneKind::Synopsis,
                    "SYNOPSIS",
                    vec![prose("t [OPTION]... FILE")],
                ),
                zone(
                    ZoneKind::Options,
                    "OPTIONS",
                    options.iter().map(|o| opt(o, ArgPolicy::None)).collect(),
                ),
            ],
        }
    }

    fn no_duplicate_spans(r: &MatchResult) {
        let mut spans: Vec<Span> = r.matches.iter().map(|m| m.span).collect();
        spans.sort();
        spans.dedup();
        assert_eq!(
            spans.len(),
            r.matches.len(),
            "every span is matched once: {:?}",
            r.matches
        );
    }

    #[test]
    fn operand_patterns_apply_only_when_the_regex_matches() {
        let page = Page {
            name: "chmod".into(),
            section: "1".into(),
            zones: vec![
                zone(
                    ZoneKind::Synopsis,
                    "SYNOPSIS",
                    vec![prose("chmod MODE FILE")],
                ),
                zone(
                    ZoneKind::Description,
                    "DESCRIPTION",
                    vec![prose("an octal number is a mode")],
                ),
            ],
        };
        let toml = "[commands.chmod]\noperand_patterns = [{ regex = '^[0-7]{3,4}$', zone = \"description\", contains = \"octal\", label = \"mode\" }]\n";
        let r = run_with(&page, "chmod", "0644 file", toml);
        assert_eq!(
            r.matches
                .iter()
                .map(|m| (m.confidence, zone_of(m)))
                .collect::<Vec<_>>(),
            vec![(Confidence::Medium, 1), (Confidence::Low, 0)],
            "0644 matches the pattern, file does not"
        );
    }

    #[test]
    fn required_long_option_at_the_end_takes_nothing_and_never_repeats_a_word() {
        let page = simple_page(&["-a", "--file=FILE"]);
        let r = run(&page, "t", "--file");
        assert_eq!(
            r.matches.iter().map(|m| m.kind).collect::<Vec<_>>(),
            vec![MatchKind::Option]
        );
        let r = run(&page, "t", "-a --file x y");
        assert_eq!(
            r.matches.iter().map(|m| m.kind).collect::<Vec<_>>(),
            vec![
                MatchKind::Option,
                MatchKind::Option,
                MatchKind::OptionArg,
                MatchKind::Operand
            ]
        );
        no_duplicate_spans(&r);
    }

    #[test]
    fn inline_values_yield_exact_key_spans_only_for_unquoted_words() {
        let page = simple_page(&["-o option", "--opt=KEY"]);
        let toml = "[commands.t]\narg_lookups = [{ option = \"--opt\", page = \"cfg\" }, { option = \"-o\", page = \"cfg\" }]\n";
        let input = "--opt=Port=22 -oUser=me";
        let r = run_with(&page, "t", input, toml);
        let keys: Vec<&str> = r
            .key_lookups
            .iter()
            .map(|k| &input[k.span.start..k.span.end])
            .collect();
        assert_eq!(keys, ["Port", "User"]);
        let input = "--opt Port=22 -o User=me";
        let r = run_with(&page, "t", input, toml);
        let keys: Vec<&str> = r
            .key_lookups
            .iter()
            .map(|k| &input[k.span.start..k.span.end])
            .collect();
        assert_eq!(
            keys,
            ["Port", "User"],
            "separate-word arguments are looked up, not the option word"
        );
        assert_eq!(r.key_lookups[1].key, "User");
        // The same words quoted: byte offsets would be wrong, so no lookups.
        let quoted = "'--opt=Port=22' '-oUser=me'";
        let args = vec![
            Word {
                value: "--opt=Port=22".into(),
                span: Span { start: 0, end: 15 },
                glob: false,
                expansion: false,
            },
            Word {
                value: "-oUser=me".into(),
                span: Span { start: 16, end: 27 },
                glob: false,
                expansion: false,
            },
        ];
        let knowledge = Knowledge::from_toml(toml, "").expect("knowledge");
        let r = match_args(quoted, &page, "t", &args, &knowledge, &[]);
        assert!(r.key_lookups.is_empty(), "quoted words get no key spans");
        assert_eq!(
            r.matches.len(),
            3,
            "the option, and -o with its attached value"
        );
        assert!(
            r.matches
                .iter()
                .all(|m| m.span == args[0].span || m.span == args[1].span),
            "quoted words keep whole-word spans"
        );
    }

    #[test]
    fn short_groups_split_spans_only_for_plain_ascii_words() {
        let page = simple_page(&["-a", "-f FILE"]);
        let input = "-fARCH -afARCH -f";
        let r = run(&page, "t", input);
        let texts: Vec<(&str, MatchKind)> = r
            .matches
            .iter()
            .map(|m| (&input[m.span.start..m.span.end], m.kind))
            .collect();
        assert_eq!(
            texts,
            vec![
                ("-f", MatchKind::Option),
                ("ARCH", MatchKind::OptionArg),
                ("-a", MatchKind::Option),
                ("f", MatchKind::Option),
                ("ARCH", MatchKind::OptionArg),
                ("-f", MatchKind::Option)
            ],
            "attached value is its own span wherever the letter sits; a trailing -f takes nothing"
        );
        let input = "-a\u{e9}";
        let r = run(&page, "t", input);
        let word = Span {
            start: 0,
            end: input.len(),
        };
        assert!(
            r.matches.iter().all(|m| m.span == word),
            "non-ASCII words keep whole-word spans: {:?}",
            r.matches
        );
    }

    #[test]
    fn bare_groups_keep_whole_word_spans_when_quoted() {
        let tagged = |t: &str| Paragraph {
            tag: Some(t.into()),
            text: t.into(),
            option: None,
        };
        let page = Page {
            name: "ps".into(),
            section: "1".into(),
            zones: vec![zone(
                ZoneKind::Other,
                "SELECTION",
                vec![tagged("a"), tagged("u")],
            )],
        };
        let toml = "[commands.ps]\nbare_shorts = true\n";
        let knowledge = Knowledge::from_toml(toml, "").expect("knowledge");
        let input = "'au'";
        let args = vec![Word {
            value: "au".into(),
            span: Span { start: 0, end: 4 },
            glob: false,
            expansion: false,
        }];
        let r = match_args(input, &page, "ps", &args, &knowledge, &[]);
        assert_eq!(r.matches.len(), 2);
        assert!(r.matches.iter().all(|m| m.span == args[0].span));
        let r = run_with(&page, "ps", "au", toml);
        assert_eq!(
            r.matches.iter().map(|m| m.span).collect::<Vec<_>>(),
            vec![Span { start: 0, end: 1 }, Span { start: 1, end: 2 }]
        );
    }

    #[test]
    fn assignments_need_an_identifier_before_the_equals_sign() {
        let page = simple_page(&["-i"]);
        let toml = "[commands.env]\nwraps = true\nskip_assignments = true\n";
        let r = run_with(&page, "env", "FOO=1 _b2=x 1a=y cmd", toml);
        assert_eq!(
            r.matches.iter().map(|m| m.kind).collect::<Vec<_>>(),
            vec![MatchKind::Assignment, MatchKind::Assignment],
            "1a=y is not an assignment, so the wrapped command starts there"
        );
        assert_eq!(r.wrapped_at, Some(2));
        for bad in ["=x cmd", "A-B=x cmd", "A.b=x cmd"] {
            let r = run_with(&page, "env", bad, toml);
            assert_eq!(r.wrapped_at, Some(0), "{bad:?} starts the command");
        }
    }

    #[test]
    fn wrapper_consumes_its_own_operands_before_the_command_starts() {
        let page = Page {
            name: "timeout".into(),
            section: "1".into(),
            zones: vec![
                zone(
                    ZoneKind::Synopsis,
                    "SYNOPSIS",
                    vec![prose("timeout DURATION COMMAND")],
                ),
                zone(
                    ZoneKind::Options,
                    "OPTIONS",
                    vec![opt("-k, --kill-after=DURATION", ArgPolicy::Required)],
                ),
            ],
        };
        let toml = "[commands.timeout]\nwraps = true\noperands_before_command = 1\n";
        let r = run_with(&page, "timeout", "-k 3 5s ls -l", toml);
        assert_eq!(
            r.wrapped_at,
            Some(3),
            "5s is timeout's operand; ls starts the wrapped command"
        );
        assert_eq!(
            r.matches.len(),
            3,
            "-k, its argument, and 5s are matched; nothing after"
        );
        let r = run_with(
            &page,
            "timeout",
            "ls -l",
            "[commands.timeout]\nwraps = true\n",
        );
        assert_eq!(r.wrapped_at, Some(0));
    }
}
