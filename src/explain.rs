//! Orchestration: parse the line, resolve pages, run the matcher, recurse
//! into wrapped commands and subcommands, and number footnotes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use serde::Serialize;
use thiserror::Error;

use crate::fish::Completions;
use crate::knowledge::{CommandRules, Knowledge, KnowledgeError, Override};
use crate::manpath::{ResolveError, Resolver};
use crate::matcher::{self, Confidence, Match, MatchKind, ParaRef};
use crate::page::{OptSpec, Page, ZoneKind};
use crate::shell::{self, Construct, Item, ShellError, Span, Word};
use crate::store::{self, Store, StoreError};

#[derive(Debug, Error)]
pub enum ExplainError {
    #[error(transparent)]
    Shell(#[from] ShellError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Knowledge(#[from] KnowledgeError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpanKind {
    Command,
    Subcommand,
    Option,
    OptionArg,
    Operand,
    Shell,
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
pub struct SpanExplanation {
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub kind: SpanKind,
    pub confidence: Confidence,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub footnote: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Source {
    Page(Box<PageSource>),
    Shell { construct: Construct, text: String },
    Unknown { reason: String },
}

/// Provenance of an explanation taken from a manual page.
#[derive(Debug, Clone, Serialize)]
pub struct PageSource {
    pub name: String,
    pub section: String,
    pub path: PathBuf,
    pub zone: ZoneKind,
    pub zone_title: String,
    pub paragraph: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub option: Option<OptSpec>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Footnote {
    pub n: usize,
    pub source: Source,
}

#[derive(Debug, Clone, Serialize)]
pub struct Explanation {
    pub input: String,
    pub spans: Vec<SpanExplanation>,
    pub footnotes: Vec<Footnote>,
}

/// A page plus where it came from.
#[derive(Debug)]
pub struct LoadedPage {
    pub page: Page,
    pub path: PathBuf,
}

pub struct Explainer {
    resolver: Resolver,
    store: Option<Store>,
    knowledge: Knowledge,
    completions: Option<Completions>,
    loaded: HashMap<String, Option<Rc<LoadedPage>>>,
    enrichment: HashMap<String, Rc<Vec<Override>>>,
}

/// One span before footnote numbering.
struct Raw {
    span: Span,
    kind: SpanKind,
    confidence: Confidence,
    label: Option<String>,
    source: Source,
}

impl Explainer {
    pub fn new(resolver: Resolver, store: Option<Store>, knowledge: Knowledge) -> Self {
        Self {
            resolver,
            store,
            knowledge,
            completions: None,
            loaded: HashMap::new(),
            enrichment: HashMap::new(),
        }
    }

    /// Mine fish completion files for argument policies the pages omit.
    pub fn with_completions(mut self, completions: Completions) -> Self {
        self.completions = Some(completions);
        self
    }

    fn enrichment(&mut self, command: &str) -> Rc<Vec<Override>> {
        if let Some(e) = self.enrichment.get(command) {
            return e.clone();
        }
        let overrides = self
            .completions
            .as_ref()
            .map(|c| c.overrides_for(command))
            .unwrap_or_default();
        let rc = Rc::new(overrides);
        self.enrichment.insert(command.to_string(), rc.clone());
        rc
    }

    pub fn resolver(&self) -> &Resolver {
        &self.resolver
    }

    pub fn store(&self) -> Option<&Store> {
        self.store.as_ref()
    }

    pub fn knowledge(&self) -> &Knowledge {
        &self.knowledge
    }

    /// Resolve, extract (or load from cache), and index a page.
    pub fn page(
        &mut self,
        name: &str,
        section: Option<&str>,
    ) -> Result<Option<Rc<LoadedPage>>, ExplainError> {
        let key = match section {
            Some(s) => format!("{name}({s})"),
            None => name.to_string(),
        };
        if let Some(hit) = self.loaded.get(&key) {
            return Ok(hit.clone());
        }
        let loaded = self.load_uncached(name, section)?.map(Rc::new);
        self.loaded.insert(key, loaded.clone());
        Ok(loaded)
    }

    fn load_uncached(
        &mut self,
        name: &str,
        section: Option<&str>,
    ) -> Result<Option<LoadedPage>, ExplainError> {
        let file = match self.resolver.find(name, section) {
            Ok(f) => f,
            Err(ResolveError::NotFound { .. }) => return Ok(None),
            Err(e) => {
                eprintln!("exsh: {e}");
                return Ok(None);
            }
        };
        let source = match crate::manpath::read_source(&file.path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("exsh: {e}");
                return Ok(None);
            }
        };
        let meta = store::page_meta(&file.name, &file.section, &file.path, &source);
        if let Some(store) = &self.store {
            if let Some(page) = store.cached(&meta)? {
                return Ok(Some(LoadedPage {
                    page,
                    path: file.path,
                }));
            }
        }
        let mut page = crate::groff::extract(&source);
        // The file is the identity: docker-run.1 says `.TH DOCKER` and
        // builtins.1 redirects to bash.1.
        page.name = file.name.clone();
        page.section = file.section.clone();
        if let Some(store) = &mut self.store {
            store.insert(&meta, &page)?;
        }
        Ok(Some(LoadedPage {
            page,
            path: file.path,
        }))
    }

    pub fn explain(&mut self, input: &str) -> Result<Explanation, ExplainError> {
        let items = shell::parse(input)?;
        let mut raws: Vec<Raw> = Vec::new();
        for item in items {
            match item {
                Item::Command { name, args, .. } => {
                    self.explain_command(input, &name, &args, &mut raws)?;
                }
                Item::Construct { kind, span, text } => {
                    let source = self.shell_source(kind, &text);
                    raws.push(Raw {
                        span,
                        kind: SpanKind::Shell,
                        confidence: Confidence::High,
                        label: None,
                        source,
                    });
                }
            }
        }
        Ok(number_footnotes(input, raws))
    }

    fn shell_source(&self, kind: Construct, text: &str) -> Source {
        let explanation = match kind {
            Construct::Keyword => self.knowledge.keyword_text(text),
            _ => self.knowledge.construct_text(kind.as_str()),
        };
        match explanation {
            Some(t) => Source::Shell {
                construct: kind,
                text: t.to_string(),
            },
            None => Source::Unknown {
                reason: format!("no explanation for shell construct {}", kind.as_str()),
            },
        }
    }

    fn explain_command(
        &mut self,
        input: &str,
        name: &Word,
        args: &[Word],
        out: &mut Vec<Raw>,
    ) -> Result<(), ExplainError> {
        let base = name
            .value
            .rsplit('/')
            .next()
            .unwrap_or(&name.value)
            .to_string();
        if name.expansion || base.is_empty() {
            out.push(Raw {
                span: name.span,
                kind: SpanKind::Unknown,
                confidence: Confidence::Low,
                label: None,
                source: Source::Unknown {
                    reason: "command name is not a literal word".into(),
                },
            });
            return Ok(());
        }
        let page = self.page(&base, None)?;
        let own_page = page.as_ref().is_some_and(|p| p.page.name == base);
        if !own_page {
            // `.so` aliases (builtins.1) and pageless builtins: look for a
            // tagged paragraph documenting the command word.
            if let Some((bpage, r)) = self.builtin_paragraph(&base, page.as_ref())? {
                push_para(
                    out,
                    &bpage,
                    name.span,
                    SpanKind::Command,
                    Confidence::High,
                    None,
                    Some(r),
                );
                for a in args {
                    let kind = if a.value.starts_with('-') && a.value.len() > 1 {
                        SpanKind::Option
                    } else {
                        SpanKind::Operand
                    };
                    push_para(out, &bpage, a.span, kind, Confidence::Medium, None, Some(r));
                }
                return Ok(());
            }
        }
        let Some(page) = page else {
            out.push(Raw {
                span: name.span,
                kind: SpanKind::Unknown,
                confidence: Confidence::Low,
                label: None,
                source: Source::Unknown {
                    reason: format!("no manual entry for {base}"),
                },
            });
            return Ok(());
        };
        push_para(
            out,
            &page,
            name.span,
            SpanKind::Command,
            Confidence::High,
            None,
            matcher::name_paragraph(&page.page),
        );
        self.explain_with_page(input, page, &base, args, out)
    }

    /// The paragraph documenting a builtin: first in the page the name
    /// resolved to (an alias), then in the configured builtins page.
    fn builtin_paragraph(
        &mut self,
        name: &str,
        resolved: Option<&Rc<LoadedPage>>,
    ) -> Result<Option<(Rc<LoadedPage>, ParaRef)>, ExplainError> {
        let Some(b) = self.knowledge.builtins().cloned() else {
            return Ok(None);
        };
        let kind = b.zone_kind();
        if let Some(p) = resolved {
            if let Some(r) = matcher::find_bare(&p.page, kind, name) {
                return Ok(Some((p.clone(), r)));
            }
        }
        let Some(p) = self.page(&b.page, None)? else {
            return Ok(None);
        };
        Ok(matcher::find_bare(&p.page, kind, name).map(|r| (p, r)))
    }

    fn explain_with_page(
        &mut self,
        input: &str,
        page: Rc<LoadedPage>,
        command: &str,
        args: &[Word],
        out: &mut Vec<Raw>,
    ) -> Result<(), ExplainError> {
        let enrichment = self.enrichment(command);
        let result = matcher::match_args(
            input,
            &page.page,
            command,
            args,
            &self.knowledge,
            &enrichment,
        );
        for m in &result.matches {
            self.push_match(&page, args, m, out);
        }
        if let Some(i) = result.subcommand_at {
            let rules = self.knowledge.rules(command).cloned().unwrap_or_default();
            let template = rules.subcommand_page.clone().unwrap_or_default();
            let sub = &args[i];
            let sub_name = template.replace("{sub}", &sub.value);
            match self.page(&sub_name, None)? {
                Some(sub_page) if !sub.expansion => {
                    push_para(
                        out,
                        &sub_page,
                        sub.span,
                        SpanKind::Subcommand,
                        Confidence::High,
                        None,
                        matcher::name_paragraph(&sub_page.page),
                    );
                    self.explain_with_page(input, sub_page, &sub_name, &args[i + 1..], out)?;
                }
                _ => {
                    // No page for the subcommand: treat the rest as operands
                    // of the parent, without routing again.
                    let without_routing = CommandRules {
                        subcommand_page: None,
                        ..rules
                    };
                    let rest = matcher::match_args_with_rules(
                        input,
                        &page.page,
                        command,
                        &args[i..],
                        &self.knowledge,
                        &without_routing,
                        &enrichment,
                    );
                    for m in &rest.matches {
                        self.push_match(&page, &args[i..], m, out);
                    }
                }
            }
        }
        for lookup in &result.key_lookups {
            let Some(other) = self.page(&lookup.page, None)? else {
                continue;
            };
            let Some(r) = matcher::find_tag_any(&other.page, &lookup.key) else {
                continue;
            };
            push_para(
                out,
                &other,
                lookup.span,
                SpanKind::OptionArg,
                Confidence::High,
                None,
                Some(r),
            );
        }
        if let Some(i) = result.wrapped_at {
            if let Some((cmd, rest)) = args[i..].split_first() {
                self.explain_command(input, cmd, rest, out)?;
            }
        }
        for (start, end) in result.exec_ranges {
            if let Some((cmd, rest)) = args[start..end].split_first() {
                self.explain_command(input, cmd, rest, out)?;
            }
        }
        Ok(())
    }

    fn push_match(&self, page: &Rc<LoadedPage>, args: &[Word], m: &Match, out: &mut Vec<Raw>) {
        let kind = match m.kind {
            MatchKind::Option => SpanKind::Option,
            MatchKind::OptionArg => SpanKind::OptionArg,
            MatchKind::Operand => SpanKind::Operand,
            MatchKind::Subcommand => SpanKind::Subcommand,
            MatchKind::EndOfOptions | MatchKind::Stdin | MatchKind::Assignment => SpanKind::Shell,
        };
        // A glob operand is a shell construct first.
        if m.kind == MatchKind::Operand {
            if let Some(w) = args.iter().find(|w| w.span == m.span) {
                if w.glob {
                    out.push(Raw {
                        span: m.span,
                        kind: SpanKind::Shell,
                        confidence: Confidence::High,
                        label: None,
                        source: self.shell_source(Construct::Glob, ""),
                    });
                    return;
                }
            }
        }
        match m.target {
            Some(r) => push_para(
                out,
                page,
                m.span,
                kind,
                m.confidence,
                m.label.clone(),
                Some(r),
            ),
            None => {
                let construct = match m.kind {
                    MatchKind::EndOfOptions => Construct::EndOfOptions,
                    MatchKind::Stdin => Construct::Stdin,
                    MatchKind::Assignment => Construct::Assignment,
                    _ => {
                        out.push(Raw {
                            span: m.span,
                            kind: SpanKind::Unknown,
                            confidence: Confidence::Low,
                            label: None,
                            source: Source::Unknown {
                                reason: "no matching paragraph".into(),
                            },
                        });
                        return;
                    }
                };
                out.push(Raw {
                    span: m.span,
                    kind: SpanKind::Shell,
                    confidence: Confidence::High,
                    label: None,
                    source: self.shell_source(construct, ""),
                });
            }
        }
    }
}

fn push_para(
    out: &mut Vec<Raw>,
    page: &Rc<LoadedPage>,
    span: Span,
    kind: SpanKind,
    confidence: Confidence,
    label: Option<String>,
    r: Option<ParaRef>,
) {
    let Some(r) = r else {
        out.push(Raw {
            span,
            kind: SpanKind::Unknown,
            confidence: Confidence::Low,
            label,
            source: Source::Unknown {
                reason: format!(
                    "{}({}) has no usable paragraphs",
                    page.page.name, page.page.section
                ),
            },
        });
        return;
    };
    let zone = &page.page.zones[r.zone];
    let para = &zone.paragraphs[r.para];
    out.push(Raw {
        span,
        kind,
        confidence,
        label,
        source: Source::Page(Box::new(PageSource {
            name: page.page.name.clone(),
            section: page.page.section.clone(),
            path: page.path.clone(),
            zone: zone.kind,
            zone_title: zone.title.clone(),
            paragraph: r.para,
            tag: para.tag.clone(),
            text: para.text.clone(),
            option: para.option.clone(),
        })),
    });
}

fn source_key(s: &Source) -> String {
    match s {
        Source::Page(p) => format!(
            "page:{}:{}:{}:{}",
            p.name, p.section, p.zone_title, p.paragraph
        ),
        Source::Shell { construct, text } => format!("shell:{}:{text}", construct.as_str()),
        Source::Unknown { reason } => format!("unknown:{reason}"),
    }
}

fn number_footnotes(input: &str, mut raws: Vec<Raw>) -> Explanation {
    raws.sort_by(|a, b| {
        a.span
            .start
            .cmp(&b.span.start)
            .then(b.span.end.cmp(&a.span.end))
    });
    let mut numbers: HashMap<String, usize> = HashMap::new();
    let mut footnotes = Vec::new();
    let mut spans = Vec::new();
    for r in raws {
        let key = source_key(&r.source);
        let n = match numbers.get(&key) {
            Some(&n) => n,
            None => {
                let n = footnotes.len() + 1;
                numbers.insert(key, n);
                footnotes.push(Footnote {
                    n,
                    source: r.source,
                });
                n
            }
        };
        spans.push(SpanExplanation {
            start: r.span.start,
            end: r.span.end,
            text: input[r.span.start..r.span.end].to_string(),
            kind: r.kind,
            confidence: r.confidence,
            label: r.label,
            footnote: n,
        });
    }
    Explanation {
        input: input.to_string(),
        spans,
        footnotes,
    }
}
