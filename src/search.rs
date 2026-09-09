//! `exp search`: query the indexed corpus by FTS5, regex, or fuzzy match.

use anstyle::{AnsiColor, Color, Style};
use clap::Args;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use serde::Serialize;
use thiserror::Error;

use crate::store::{Store, StoreError};

#[derive(Debug, Error)]
pub enum SearchError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("invalid regex: {0}")]
    Regex(#[from] regex::Error),
    #[error("pass --tool NAME, --category NAME, or --all")]
    NoScope,
    #[error("unknown category {0}; see `exp categories`")]
    UnknownCategory(String),
}

#[derive(Debug, Clone, Args)]
pub struct Scope {
    /// Restrict to one page (by name); repeatable.
    #[arg(long, value_name = "NAME", conflicts_with_all = ["all", "category"])]
    pub tool: Vec<String>,
    /// Restrict to a tool category (see `exp categories`).
    #[arg(long, value_name = "NAME", conflicts_with = "all")]
    pub category: Option<String>,
    /// Search everything indexed.
    #[arg(long)]
    pub all: bool,
    /// Zone to search.
    #[arg(long, value_enum, default_value_t = ZoneFilter::Options)]
    pub zone: ZoneFilter,
    /// Treat the pattern as a regular expression matched against paragraph text.
    #[arg(long, conflicts_with = "fuzzy")]
    pub regex: bool,
    /// Fuzzy-match the pattern against paragraph text.
    #[arg(long)]
    pub fuzzy: bool,
    /// Maximum number of hits.
    #[arg(long, default_value_t = 50)]
    pub limit: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ZoneFilter {
    Options,
    Description,
    Synopsis,
    Examples,
    Any,
}

impl Scope {
    /// Resolve `--tool`/`--category` into page names and `prefix-*`
    /// patterns. Empty means everything indexed.
    pub fn tools(
        &self,
        knowledge: &crate::knowledge::Knowledge,
    ) -> Result<Vec<String>, SearchError> {
        if !self.tool.is_empty() {
            return Ok(self.tool.clone());
        }
        if let Some(c) = &self.category {
            return knowledge
                .category(c)
                .map(|m| m.to_vec())
                .ok_or_else(|| SearchError::UnknownCategory(c.clone()));
        }
        if self.all {
            return Ok(Vec::new());
        }
        Err(SearchError::NoScope)
    }
}

impl ZoneFilter {
    /// SQL fragment on `zone_kind`; `options` also includes option
    /// paragraphs documented outside an OPTIONS section.
    fn sql(self) -> &'static str {
        match self {
            Self::Options => "(f.zone_kind = 'options' OR p.kind = 'optdesc')",
            Self::Description => "f.zone_kind = 'description'",
            Self::Synopsis => "f.zone_kind = 'synopsis'",
            Self::Examples => "f.zone_kind = 'examples'",
            Self::Any => "1",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    pub page: String,
    pub section: String,
    pub zone_title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub option: Option<String>,
    pub tag: Option<String>,
    pub text: String,
    /// Byte range of the match inside `text` (or `tag`) when known.
    pub highlight: Option<(usize, usize)>,
    pub highlight_in_tag: bool,
    pub score: i64,
}

struct Row {
    page: String,
    section: String,
    zone_title: String,
    option: Option<String>,
    tag: Option<String>,
    text: String,
}

fn rows(
    store: &Store,
    scope: &Scope,
    tools: &[String],
    fts_query: Option<&str>,
) -> Result<Vec<(Row, i64)>, SearchError> {
    let mut sql = format!(
        "SELECT f.page_name, f.page_section, f.zone_title, o.shorts, o.longs, p.tag, p.text{} \
         FROM paragraphs_fts f \
         JOIN paragraphs p ON p.id = f.paragraph_id \
         LEFT JOIN options o ON o.paragraph_id = p.id \
         WHERE {}",
        if fts_query.is_some() {
            ", bm25(paragraphs_fts)"
        } else {
            ", 0"
        },
        scope.zone.sql()
    );
    let mut params: Vec<String> = Vec::new();
    if !tools.is_empty() {
        let mut clauses = Vec::new();
        for t in tools {
            match t.strip_suffix('*') {
                Some(prefix) => {
                    params.push(format!(
                        "{}%",
                        prefix.replace('%', "\\%").replace('_', "\\_")
                    ));
                    clauses.push(format!("f.page_name LIKE ?{} ESCAPE '\\'", params.len()));
                }
                None => {
                    params.push(t.clone());
                    clauses.push(format!("f.page_name = ?{}", params.len()));
                }
            }
        }
        sql.push_str(&format!(" AND ({})", clauses.join(" OR ")));
    }
    if let Some(q) = fts_query {
        params.push(q.to_string());
        sql.push_str(&format!(" AND paragraphs_fts MATCH ?{}", params.len()));
        sql.push_str(" ORDER BY bm25(paragraphs_fts)");
    } else {
        sql.push_str(" ORDER BY f.page_name, f.paragraph_id");
    }
    let conn = store.connection();
    let mut stmt = conn.prepare(&sql).map_err(StoreError::from)?;
    let out = stmt
        .query_map(rusqlite::params_from_iter(params.iter()), |r| {
            let shorts: Option<String> = r.get(3)?;
            let longs: Option<String> = r.get(4)?;
            let option = shorts.map(|s| {
                let mut parts: Vec<String> = s.split_whitespace().map(String::from).collect();
                parts.extend(
                    longs
                        .unwrap_or_default()
                        .split_whitespace()
                        .map(String::from),
                );
                parts.join(", ")
            });
            let score: f64 = r.get(7)?;
            Ok((
                Row {
                    page: r.get(0)?,
                    section: r.get(1)?,
                    zone_title: r.get(2)?,
                    option,
                    tag: r.get(5)?,
                    text: r.get(6)?,
                },
                (-score * 1000.0) as i64,
            ))
        })
        .map_err(StoreError::from)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)?;
    Ok(out)
}

/// `tools` comes from [`Scope::tools`]: names and `prefix-*` patterns,
/// or empty for everything indexed.
pub fn search(
    store: &Store,
    scope: &Scope,
    tools: &[String],
    pattern: &str,
) -> Result<Results, SearchError> {
    let mut hits: Vec<Hit> = if scope.regex {
        let re = regex::RegexBuilder::new(pattern)
            .case_insensitive(true)
            .build()?;
        rows(store, scope, tools, None)?
            .into_iter()
            .filter_map(|(row, _)| {
                let in_tag = row
                    .tag
                    .as_deref()
                    .and_then(|t| re.find(t))
                    .map(|m| (m.start(), m.end()));
                if let Some(range) = in_tag {
                    return Some(hit(row, Some(range), true, 0));
                }
                let range = re.find(&row.text).map(|m| (m.start(), m.end()))?;
                Some(hit(row, Some(range), false, 0))
            })
            .collect()
    } else if scope.fuzzy {
        let mut matcher = Matcher::new(Config::DEFAULT);
        let pat = Pattern::parse(pattern, CaseMatching::Ignore, Normalization::Smart);
        let mut buf = Vec::new();
        let mut scored: Vec<Hit> = rows(store, scope, tools, None)?
            .into_iter()
            .filter_map(|(row, _)| {
                let hay = row
                    .tag
                    .as_deref()
                    .map(|t| format!("{t} {}", row.text))
                    .unwrap_or_else(|| row.text.clone());
                let score = pat.score(Utf32Str::new(&hay, &mut buf), &mut matcher)?;
                Some(hit(row, None, false, i64::from(score)))
            })
            .collect();
        scored.sort_by_key(|h| std::cmp::Reverse(h.score));
        scored
    } else {
        let q = fts_query(pattern);
        let needle = pattern.to_lowercase();
        let mut ranked: Vec<Hit> = rows(store, scope, tools, Some(&q))?
            .into_iter()
            .map(|(row, score)| {
                // `-` and ` ` have the same byte width, so offsets found in
                // the dehyphenated tag apply to the original.
                let in_tag = row
                    .tag
                    .as_deref()
                    .and_then(|t| find_ci(&dehyphen(t), &dehyphen(&needle)));
                match in_tag {
                    Some(range) => hit(row, Some(range), true, score),
                    None => {
                        let range = find_ci(&row.text, &needle);
                        hit(row, range, false, score)
                    }
                }
            })
            .collect();
        // An option spelled exactly like the pattern (`--checksum`) comes
        // first, then tags containing it, then prose mentions; bm25 only
        // orders within a tier, since it penalises long paragraphs.
        ranked.sort_by_key(|h| (rank_tier(h, &needle), std::cmp::Reverse(h.score)));
        ranked
    };
    let total = hits.len();
    hits.truncate(scope.limit);
    Ok(Results { hits, total })
}

/// Hits after ranking and truncation, plus how many matched before the limit.
#[derive(Debug, Clone, Serialize)]
pub struct Results {
    pub hits: Vec<Hit>,
    pub total: usize,
}

/// Hyphens and spaces are interchangeable when comparing a typed pattern
/// with an option spelling (`dry run` versus `--dry-run`).
fn dehyphen(s: &str) -> String {
    s.replace('-', " ")
}

fn rank_tier(h: &Hit, needle: &str) -> u8 {
    let wanted = dehyphen(needle);
    let exact = h.option.as_deref().is_some_and(|o| {
        o.split(", ").any(|sp| {
            dehyphen(sp.trim_start_matches('-').trim_end_matches('='))
                .trim()
                .eq_ignore_ascii_case(wanted.trim())
        })
    });
    if exact {
        0
    } else if h.highlight_in_tag {
        1
    } else {
        2
    }
}

fn hit(row: Row, highlight: Option<(usize, usize)>, in_tag: bool, score: i64) -> Hit {
    Hit {
        page: row.page,
        section: row.section,
        zone_title: row.zone_title,
        option: row.option,
        tag: row.tag,
        text: row.text,
        highlight,
        highlight_in_tag: in_tag,
        score,
    }
}

/// Quote each word so FTS5 syntax characters in user input are literal.
fn fts_query(pattern: &str) -> String {
    pattern
        .split_whitespace()
        .map(|w| format!("\"{}\"", w.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ")
}

fn find_ci(hay: &str, needle_lower: &str) -> Option<(usize, usize)> {
    if needle_lower.is_empty() {
        return None;
    }
    let lower = hay.to_lowercase();
    if lower.len() != hay.len() {
        // Case folding changed byte lengths; fall back to a plain search.
        return hay.find(needle_lower).map(|s| (s, s + needle_lower.len()));
    }
    lower
        .find(needle_lower)
        .map(|s| (s, s + needle_lower.len()))
}

/// `rsync(1) §OPTIONS  -c, --checksum — <matched text, hit highlighted>`
pub fn format_hit(h: &Hit, color: bool) -> String {
    let bold = if color {
        Style::new().bold()
    } else {
        Style::new()
    };
    let mark = if color {
        Style::new()
            .fg_color(Some(Color::Ansi(AnsiColor::BrightYellow)))
            .bold()
    } else {
        Style::new()
    };
    let head = match &h.option {
        Some(o) => o.clone(),
        None => h.tag.clone().unwrap_or_default(),
    };
    let head = if head.is_empty() {
        String::new()
    } else {
        format!("  {head}")
    };
    let snippet = snippet(h, mark, color);
    format!(
        "{bold}{}({}){bold:#} \u{a7}{}{head} \u{2014} {snippet}",
        h.page, h.section, h.zone_title
    )
}

/// One line of context around the highlighted match.
fn snippet(h: &Hit, mark: Style, color: bool) -> String {
    let (source, range) = match (h.highlight, h.highlight_in_tag) {
        (Some(r), true) => (h.tag.as_deref().unwrap_or(""), Some(r)),
        (Some(r), false) => (h.text.as_str(), Some(r)),
        (None, _) => (h.text.as_str(), None),
    };
    let window = 60usize;
    let Some((s, e)) = range else {
        let first: String = source.chars().take(window * 2).collect();
        return first.replace('\n', " ");
    };
    let start = floor_char(source, s.saturating_sub(window));
    let end = ceil_char(source, (e + window).min(source.len()));
    let mut out = String::new();
    if start > 0 {
        out.push('\u{2026}');
    }
    out.push_str(&source[start..s]);
    if color {
        out.push_str(&format!("{mark}{}{mark:#}", &source[s..e]));
    } else {
        out.push_str(&format!("[{}]", &source[s..e]));
    }
    out.push_str(&source[e..end]);
    if end < source.len() {
        out.push('\u{2026}');
    }
    out.replace('\n', " ")
}

fn floor_char(s: &str, mut i: usize) -> usize {
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_char(s: &str, mut i: usize) -> usize {
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}
