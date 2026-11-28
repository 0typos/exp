//! `exp search` over pages indexed from the fixtures. Tier: fast.

use crate::common;

use exp::explain::Explainer;
use exp::search::{Hit, Scope, ZoneFilter, search};

fn scope(tool: Option<&str>, zone: ZoneFilter) -> Scope {
    Scope {
        tool: tool.map(String::from).into_iter().collect(),
        category: None,
        all: tool.is_none(),
        zone,
        regex: false,
        fuzzy: false,
        limit: 50,
    }
}

fn run(ex: &Explainer, scope: &Scope, pattern: &str) -> Vec<Hit> {
    let tools = scope.tools(ex.knowledge()).expect("scope resolves");
    search(ex.store().expect("store"), scope, &tools, pattern)
        .expect("search")
        .hits
}

fn indexed() -> Explainer {
    let mut ex = common::explainer();
    for tool in ["rsync", "tar", "grep"] {
        ex.page(tool, None).expect("load").expect("fixture exists");
    }
    ex
}

#[test]
fn fts_match_scoped_to_one_tool_returns_the_option_paragraph() {
    let ex = indexed();
    let hits = run(&ex, &scope(Some("rsync"), ZoneFilter::Options), "checksum");
    assert!(!hits.is_empty(), "rsync documents --checksum");
    assert!(
        hits.iter().all(|h| h.page == "rsync"),
        "scope restricts to rsync"
    );
    let top = &hits[0];
    assert!(
        top.option
            .as_deref()
            .is_some_and(|o| o.contains("--checksum"))
            && top.highlight_in_tag,
        "the option spelled --checksum ranks above prose mentions, got {top:?}"
    );
}

#[test]
fn zone_filter_keeps_prose_out_of_option_searches() {
    let ex = indexed();
    let options = run(&ex, &scope(Some("tar"), ZoneFilter::Options), "traditional");
    assert!(
        options.iter().all(|h| h.option.is_some()),
        "options zone yields option paragraphs only"
    );
    let any = run(&ex, &scope(Some("tar"), ZoneFilter::Any), "traditional");
    assert!(
        any.len() > options.len(),
        "prose paragraphs mention 'traditional' too"
    );
}

#[test]
fn regex_and_fuzzy_modes_find_the_same_option() {
    let ex = indexed();
    let mut re = scope(None, ZoneFilter::Options);
    re.regex = true;
    let hits = run(&ex, &re, r"^--(include|exclude)\b");
    let pages: std::collections::HashSet<&str> = hits.iter().map(|h| h.page.as_str()).collect();
    assert!(
        pages.contains("grep") && pages.contains("tar"),
        "both grep and tar have --include/--exclude"
    );
    let mut fz = scope(Some("grep"), ZoneFilter::Options);
    fz.fuzzy = true;
    let hits = run(&ex, &fz, "line numbr");
    assert!(
        hits.iter().any(|h| h
            .option
            .as_deref()
            .is_some_and(|o| o.contains("--line-number"))),
        "fuzzy match tolerates the typo"
    );
}

#[test]
fn fts_syntax_characters_in_the_pattern_are_literal() {
    let ex = indexed();
    let _ = run(&ex, &scope(None, ZoneFilter::Any), "size\" OR (");
}

#[test]
fn category_scope_expands_to_members_and_prefix_patterns() {
    let mut ex = common::explainer();
    for tool in ["git", "git-log", "git-commit", "tar"] {
        ex.page(tool, None).expect("load").expect("fixture exists");
    }
    let mut sc = scope(None, ZoneFilter::Options);
    sc.all = false;
    sc.category = Some("git".into());
    let hits = run(&ex, &sc, "commit");
    let pages: std::collections::HashSet<&str> = hits.iter().map(|h| h.page.as_str()).collect();
    assert!(
        pages.contains("git-commit") && pages.contains("git-log"),
        "git-* covers subcommand pages: {pages:?}"
    );
    assert!(!pages.contains("tar"), "members only");
    sc.category = Some("nope".into());
    assert!(
        sc.tools(ex.knowledge()).is_err(),
        "unknown category is an error"
    );
    let none = scope(None, ZoneFilter::Options);
    let mut none = none;
    none.all = false;
    assert!(none.tools(ex.knowledge()).is_err(), "no scope is an error");
}
