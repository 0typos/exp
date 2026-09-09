//! Paragraph builder shared by the man(7) and mdoc(7) extractors.

use crate::optspec::parse_tag;
use crate::page::{Page, Paragraph, Zone, ZoneKind};

#[derive(Debug, Default)]
struct Para {
    tag: Option<String>,
    text: String,
    /// A fresh `.PP` paragraph whose first line may turn out to be a tag
    /// (docbook `.PP tag .RS body .RE`, docker `.PP tag` + indented body).
    tentative: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingTag {
    New,
    Append,
}

#[derive(Debug, Default)]
pub struct Builder {
    pub page: Page,
    para: Option<Para>,
    pending_tag: Option<PendingTag>,
    depth: usize,
    nofill: bool,
    pp_fresh: bool,
    parent_title: String,
    parent_kind: Option<ZoneKind>,
}

pub fn looks_like_tag(s: &str) -> bool {
    parse_tag(s).is_some()
}

impl Builder {
    pub fn open_zone(&mut self, title: &str, is_sub: bool) {
        self.finish();
        let title = title.trim();
        let (full, kind) = if is_sub {
            let kind = match self.parent_kind {
                Some(ZoneKind::Other) | None => ZoneKind::from_title(title),
                Some(k) => k,
            };
            (format!("{} / {}", self.parent_title, title), kind)
        } else {
            self.parent_title = title.to_string();
            let kind = ZoneKind::from_title(title);
            self.parent_kind = Some(kind);
            (title.to_string(), kind)
        };
        self.page.zones.push(Zone {
            kind,
            title: full,
            paragraphs: Vec::new(),
        });
        self.depth = 0;
        self.pp_fresh = false;
    }

    fn ensure_zone(&mut self) {
        if self.page.zones.is_empty() {
            self.page.zones.push(Zone {
                kind: ZoneKind::Other,
                title: String::new(),
                paragraphs: Vec::new(),
            });
        }
    }

    pub fn depth(&self) -> usize {
        self.depth
    }

    pub fn zone_kind(&self) -> Option<ZoneKind> {
        self.page.zones.last().map(|z| z.kind)
    }

    pub fn expect_tag(&mut self, append: bool) {
        self.pending_tag = Some(if append {
            PendingTag::Append
        } else {
            PendingTag::New
        });
    }

    /// `.IP tag` / `.It tag`: `top_level` says whether this list item sits at
    /// the outermost list level, where every item is its own paragraph.
    pub fn tagged_at(&mut self, tag: &str, top_level: bool) {
        let tag = tag.trim();
        if tag.is_empty() || tag == "\u{2022}" || tag == "-" || tag == "*" || tag == "o" {
            if top_level {
                self.finish();
                self.para = Some(Para::default());
            } else {
                self.newline();
            }
            if !tag.is_empty() {
                self.push_glued("\u{2022} ");
            }
            return;
        }
        if top_level || looks_like_tag(tag) {
            // Consecutive tags without a body share one paragraph (`.TQ`,
            // ssh's four `.It Fl L` forms).
            if let Some(p) = self.para.as_mut() {
                if p.text.trim().is_empty() {
                    if let Some(existing) = p.tag.as_mut() {
                        existing.push_str(", ");
                        existing.push_str(tag);
                        return;
                    }
                }
            }
            self.finish();
            self.para = Some(Para {
                tag: Some(tag.to_string()),
                ..Para::default()
            });
        } else {
            self.newline();
            self.append(tag);
            self.newline();
        }
    }

    pub fn tagged(&mut self, tag: &str) {
        let top = self.depth == 0;
        self.tagged_at(tag, top);
    }

    pub fn push_text(&mut self, t: &str) {
        match self.pending_tag.take() {
            Some(PendingTag::New) => self.tagged(t),
            Some(PendingTag::Append) => match self.para.as_mut() {
                Some(p) if p.tag.is_some() && p.text.trim().is_empty() => {
                    let tag = p.tag.get_or_insert_with(String::new);
                    tag.push_str(", ");
                    tag.push_str(t.trim());
                }
                _ => self.tagged(t),
            },
            None => {
                if self.pp_fresh {
                    self.pp_fresh = false;
                    self.finish();
                    self.para = Some(Para {
                        tag: None,
                        text: t.trim().to_string(),
                        tentative: true,
                    });
                    return;
                }
                let starts_indented = t.starts_with(' ') || t.starts_with('\t');
                if starts_indented {
                    self.promote_tentative(true);
                }
                if let Some(p) = self.para.as_mut() {
                    p.tentative = false;
                }
                self.append(t);
            }
        }
    }

    /// Text row that must stay on its own line (tables, displays).
    pub fn push_line(&mut self, t: &str) {
        self.newline();
        self.append(t);
        self.newline();
    }

    pub fn push_glued(&mut self, t: &str) {
        let p = self.para.get_or_insert_with(Para::default);
        p.text.push_str(t);
    }

    fn append(&mut self, t: &str) {
        let nofill = self.nofill;
        let p = self.para.get_or_insert_with(Para::default);
        let starts_indented = t.starts_with(' ') || t.starts_with('\t');
        if !(p.text.is_empty() || p.text.ends_with('\n')) {
            p.text
                .push(if nofill || starts_indented { '\n' } else { ' ' });
        }
        p.text.push_str(t);
    }

    pub fn newline(&mut self) {
        if let Some(p) = self.para.as_mut() {
            if !p.text.is_empty() && !p.text.ends_with('\n') {
                p.text.push('\n');
            }
        }
    }

    /// `.PP`: a new prose paragraph at the top level, a break otherwise.
    pub fn plain_paragraph(&mut self) {
        if self.depth == 0 {
            self.finish();
            self.pp_fresh = true;
        } else {
            self.newline();
        }
    }

    pub fn break_paragraph(&mut self) {
        if self.depth == 0 {
            self.finish();
        } else {
            self.newline();
        }
    }

    pub fn indent(&mut self) {
        self.promote_tentative(false);
        self.depth += 1;
    }

    pub fn dedent(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    pub fn set_nofill(&mut self, on: bool) {
        self.nofill = on;
        self.newline();
    }

    /// Turn a one-line tentative paragraph into a tag. With `only_options`,
    /// only when the line parses as an option tag.
    fn promote_tentative(&mut self, only_options: bool) {
        let Some(p) = self.para.as_mut() else {
            return;
        };
        if !p.tentative || p.tag.is_some() || p.text.contains('\n') || p.text.is_empty() {
            return;
        }
        if only_options && !looks_like_tag(&p.text) {
            return;
        }
        p.tag = Some(std::mem::take(&mut p.text));
        p.tentative = false;
    }

    pub fn finish(&mut self) {
        self.pp_fresh = false;
        self.pending_tag = None;
        let Some(p) = self.para.take() else {
            return;
        };
        let text = clean(&p.text);
        let tag = p.tag.map(|t| collapse_ws(&t)).filter(|t| !t.is_empty());
        if text.is_empty() && tag.is_none() {
            return;
        }
        let option = tag.as_deref().and_then(parse_tag);
        self.ensure_zone();
        let zone = self
            .page
            .zones
            .last_mut()
            .expect("invariant: ensure_zone pushed a zone");
        zone.paragraphs.push(Paragraph { tag, text, option });
    }

    pub fn finish_page(mut self) -> Page {
        self.finish();
        self.page
            .zones
            .retain(|z| !z.paragraphs.is_empty() || !z.title.is_empty());
        self.page
    }
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank_run = 0;
    for line in text.lines() {
        let line = collapse_ws(line);
        if line.is_empty() {
            blank_run += 1;
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
            if blank_run > 0 {
                out.push('\n');
            }
        }
        blank_run = 0;
        out.push_str(&line);
    }
    out
}
