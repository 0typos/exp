use std::io::{IsTerminal, Read, Write};
use std::path::PathBuf;

use anyhow::{Context, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};

use exp::explain::Explainer;
use exp::fish::Completions;
use exp::knowledge::Knowledge;
use exp::manpath::Resolver;
use exp::store::Store;

/// Explain a shell command line from locally installed man pages.
///
/// `exp 'tar -xzvf a.tgz'` is short for `exp explain 'tar -xzvf a.tgz'`.
#[derive(Parser)]
#[command(name = "exp", version, about)]
struct Cli {
    #[command(flatten)]
    global: Global,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Args, Clone)]
struct Global {
    /// Manual page root(s) to search instead of the system manpath.
    #[arg(long, global = true, value_name = "DIR")]
    manpath: Vec<PathBuf>,
    /// Cache database path (default: $XDG_CACHE_HOME/exp/cache.sqlite).
    #[arg(long, global = true, value_name = "FILE")]
    cache: Option<PathBuf>,
    /// Do not read or write the page cache.
    #[arg(long, global = true)]
    no_cache: bool,
    /// Disable colour (also honours NO_COLOR).
    #[arg(long, global = true)]
    no_color: bool,
    /// When to colour output.
    #[arg(long, global = true, value_enum, default_value_t = ColorMode::Auto)]
    color: ColorMode,
    /// Emit JSON (same as --format json).
    #[arg(long, global = true)]
    json: bool,
    /// Output format for explain.
    #[arg(long, global = true, value_enum, default_value_t = OutputFormat::Pretty)]
    format: OutputFormat,
}

#[derive(Clone, Copy, ValueEnum)]
enum OutputFormat {
    /// Highlighted command line and a table of explanations.
    Pretty,
    /// Highlighted command line, ruler, and plain footnotes.
    Text,
    Json,
    Markdown,
}

impl OutputFormat {
    fn into_render(self, json_flag: bool) -> exp::render::Format {
        if json_flag {
            return exp::render::Format::Json;
        }
        match self {
            Self::Pretty => exp::render::Format::Pretty,
            Self::Text => exp::render::Format::Text,
            Self::Json => exp::render::Format::Json,
            Self::Markdown => exp::render::Format::Markdown,
        }
    }
}

/// Terminal width for wrapping: the tty's, else $COLUMNS, else 100.
fn terminal_width() -> usize {
    if let Some((terminal_size::Width(w), _)) = terminal_size::terminal_size() {
        return usize::from(w).clamp(60, 200);
    }
    std::env::var("COLUMNS")
        .ok()
        .and_then(|c| c.parse().ok())
        .map(|w: usize| w.clamp(60, 200))
        .unwrap_or(100)
}

#[derive(Clone, Copy, ValueEnum)]
enum ColorMode {
    Auto,
    Always,
    Never,
}

#[derive(Subcommand)]
enum Cmd {
    /// Explain a command line.
    Explain {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        line: Vec<String>,
    },
    /// Dump the extracted zones and paragraphs of a page.
    Page {
        name: String,
        #[arg(short, long)]
        section: Option<String>,
    },
    /// Index pages into the cache ahead of time.
    Index {
        /// Index every page on the manpath.
        #[arg(long)]
        all: bool,
        /// After indexing, report pages whose extraction looks incomplete.
        #[arg(long)]
        report: bool,
        tools: Vec<String>,
    },
    /// Search indexed option and prose text.
    Search {
        #[command(flatten)]
        scope: exp::search::Scope,
        pattern: String,
    },
    /// List tool categories usable with `search --category`.
    Categories,
}

const SUBCOMMANDS: &[&str] = &["explain", "page", "index", "search", "categories", "help"];
const GLOBAL_FLAGS_WITH_VALUE: &[&str] = &["--manpath", "--cache", "--color", "--format"];

/// Insert `explain` when the first non-flag word is not a subcommand, so
/// `exp tar -xzvf a.tgz` and a bare `exp` (stdin) both explain.
fn normalize_argv(argv: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(argv.len() + 1);
    let mut iter = argv.into_iter();
    out.extend(iter.next());
    let mut expect_value = false;
    let mut decided = false;
    for a in iter {
        if !decided {
            if expect_value {
                expect_value = false;
            } else if a == "--" {
                out.push("explain".into());
                decided = true;
            } else if a.starts_with('-') {
                if GLOBAL_FLAGS_WITH_VALUE.contains(&a.as_str()) {
                    expect_value = true;
                } else if !a.starts_with("--") && a.len() > 2
                    || !a.contains('=') && !is_global_flag(&a)
                {
                    // A flag exp does not own: the command line starts here.
                    out.push("explain".into());
                    decided = true;
                }
            } else {
                if !SUBCOMMANDS.contains(&a.as_str()) {
                    out.push("explain".into());
                }
                decided = true;
            }
        }
        out.push(a);
    }
    if !decided {
        out.push("explain".into());
    }
    out
}

fn is_global_flag(a: &str) -> bool {
    let name = a.split('=').next().unwrap_or(a);
    matches!(
        name,
        "--manpath"
            | "--cache"
            | "--no-cache"
            | "--no-color"
            | "--color"
            | "--json"
            | "-h"
            | "--help"
            | "-V"
            | "--version"
    )
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse_from(normalize_argv(std::env::args().collect()));
    let global = cli.global.clone();
    match cli.cmd {
        Cmd::Explain { line } => explain(&global, line),
        Cmd::Page { name, section } => page(&global, &name, section.as_deref()),
        Cmd::Index { all, report, tools } => index(&global, all, report, tools),
        Cmd::Search { scope, pattern } => search(&global, scope, &pattern),
        Cmd::Categories => categories(&global),
    }
}

/// Write to stdout, treating a closed pipe (`exp ... | head`) as success.
fn emit(text: &str) -> anyhow::Result<()> {
    let mut out = std::io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => std::process::exit(0),
        other => Ok(other?),
    }
}

fn resolver(g: &Global) -> Resolver {
    if g.manpath.is_empty() {
        Resolver::from_env()
    } else {
        Resolver::with_dirs(g.manpath.clone())
    }
}

fn store(g: &Global) -> anyhow::Result<Option<Store>> {
    if g.no_cache {
        return Ok(None);
    }
    let path = g.cache.clone().unwrap_or_else(Store::default_path);
    Ok(Some(Store::open(&path).with_context(|| {
        format!("open cache {}", path.display())
    })?))
}

fn explainer(g: &Global) -> anyhow::Result<Explainer> {
    Ok(Explainer::new(resolver(g), store(g)?, Knowledge::load()?)
        .with_completions(Completions::from_env()))
}

fn use_color(g: &Global) -> bool {
    match g.color {
        ColorMode::Always => true,
        ColorMode::Never => false,
        ColorMode::Auto => {
            !g.no_color
                && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
                && std::io::stdout().is_terminal()
        }
    }
}

fn read_line(line: Vec<String>) -> anyhow::Result<String> {
    if !line.is_empty() {
        return Ok(line.join(" "));
    }
    let mut buf = String::new();
    std::io::stdin()
        .read_to_string(&mut buf)
        .context("read stdin")?;
    let trimmed = buf.trim_end_matches(['\n', '\r']).trim_start();
    if trimmed.is_empty() {
        bail!("nothing to explain: pass a command line or pipe one on stdin");
    }
    Ok(trimmed.to_string())
}

fn explain(g: &Global, line: Vec<String>) -> anyhow::Result<()> {
    let input = read_line(line)?;
    let mut ex = explainer(g)?;
    let explanation = ex.explain(&input)?;
    let format = g.format.into_render(g.json);
    let mut text = exp::render::render(&explanation, format, use_color(g), terminal_width());
    if !text.ends_with('\n') {
        text.push('\n');
    }
    emit(&text)
}

fn page(g: &Global, name: &str, section: Option<&str>) -> anyhow::Result<()> {
    let mut ex = explainer(g)?;
    let Some(loaded) = ex.page(name, section)? else {
        bail!("no manual entry for {name}");
    };
    if g.json {
        return emit(&format!(
            "{}\n",
            serde_json::to_string_pretty(&loaded.page)?
        ));
    }
    let p = &loaded.page;
    let mut out = format!(
        "# {}({}) from {}\n",
        p.name,
        p.section,
        loaded.path.display()
    );
    for z in &p.zones {
        out.push_str(&format!("\n## [{}] {}\n", z.kind.as_str(), z.title));
        for (i, para) in z.paragraphs.iter().enumerate() {
            let opt = para
                .option
                .as_ref()
                .map(|o| {
                    format!(
                        " {{{} {}{}}}",
                        o.header(),
                        o.arg_policy.as_str(),
                        o.arg_name
                            .as_deref()
                            .map(|a| format!(" {a}"))
                            .unwrap_or_default()
                    )
                })
                .unwrap_or_default();
            out.push_str(&format!("--- {i} {}{opt}\n", para.kind()));
            if let Some(t) = &para.tag {
                out.push_str(&format!("TAG: {t}\n"));
            }
            out.push_str(&para.text);
            out.push('\n');
        }
    }
    emit(&out)
}

fn index(g: &Global, all: bool, report: bool, tools: Vec<String>) -> anyhow::Result<()> {
    if g.no_cache {
        bail!("--no-cache makes indexing pointless");
    }
    if !all && tools.is_empty() {
        bail!("pass tool names or --all");
    }
    let mut ex = explainer(g)?;
    let targets: Vec<(String, Option<String>)> = if all {
        ex.resolver()
            .all_pages()
            .into_iter()
            .map(|p| (p.name, Some(p.section)))
            .collect()
    } else {
        tools.into_iter().map(|t| (t, None)).collect()
    };
    let mut done = 0usize;
    let mut missing: Vec<String> = Vec::new();
    for (name, section) in targets {
        match ex.page(&name, section.as_deref())? {
            Some(_) => done += 1,
            None => {
                if !all {
                    eprintln!("exp: no manual entry for {name}");
                }
                missing.push(match section {
                    Some(s) => format!("{name}({s})"),
                    None => name,
                });
            }
        }
    }
    eprintln!("indexed {done} page(s), {} missing", missing.len());
    if !report {
        return Ok(());
    }
    let health = ex
        .store()
        .expect("invariant: cache enabled above")
        .health()?;
    if g.json {
        return emit(&format!("{}\n", serde_json::to_string_pretty(&health)?));
    }
    let mut out = format!("{} page(s) in the cache\n", health.pages);
    for (title, list) in [
        ("listed on disk but not resolvable or readable", &missing),
        ("no NAME zone", &health.no_name),
        ("fewer than two paragraphs", &health.tiny),
        (
            "SYNOPSIS has options but none were extracted",
            &health.dashes_without_options,
        ),
    ] {
        out.push_str(&format!("\n{}: {}\n", title, list.len()));
        for name in list.iter().take(40) {
            out.push_str(&format!("  {name}\n"));
        }
        if list.len() > 40 {
            out.push_str(&format!("  ... {} more\n", list.len() - 40));
        }
    }
    emit(&out)
}

fn categories(g: &Global) -> anyhow::Result<()> {
    let knowledge = Knowledge::load()?;
    if g.json {
        let map: std::collections::BTreeMap<&str, &[String]> = knowledge.categories().collect();
        return emit(&format!("{}\n", serde_json::to_string_pretty(&map)?));
    }
    let mut out = String::new();
    for (name, members) in knowledge.categories() {
        out.push_str(&format!("{name}: {}\n", members.join(" ")));
    }
    emit(&out)
}

fn search(g: &Global, scope: exp::search::Scope, pattern: &str) -> anyhow::Result<()> {
    if g.no_cache {
        bail!("search needs the cache; drop --no-cache");
    }
    // Named tools are indexed on demand; --all searches what is indexed.
    let mut ex = explainer(g)?;
    let tools = scope.tools(ex.knowledge())?;
    for tool in tools.iter().filter(|t| !t.ends_with('*')) {
        if ex.page(tool, None)?.is_none() && !scope.tool.is_empty() {
            bail!("no manual entry for {tool}");
        }
    }
    let store = ex.store().expect("invariant: cache enabled above");
    let results = exp::search::search(store, &scope, &tools, pattern)?;
    if g.json {
        return emit(&format!("{}\n", serde_json::to_string_pretty(&results)?));
    }
    let color = use_color(g);
    let mut out = String::new();
    for h in &results.hits {
        out.push_str(&exp::search::format_hit(h, color));
        out.push('\n');
    }
    emit(&out)?;
    let indexed = store.indexed_pages()?.len();
    if results.hits.is_empty() {
        eprintln!("no matches");
    } else if results.total > results.hits.len() {
        eprintln!(
            "showing {} of {} hits; raise --limit or narrow with --tool/--category/--zone",
            results.hits.len(),
            results.total
        );
    }
    if (scope.all || tools.iter().any(|t| t.ends_with('*'))) && indexed < 500 {
        eprintln!(
            "note: only {indexed} page(s) are indexed; run `exp index --all` to search the whole manpath"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::normalize_argv;

    fn norm(args: &[&str]) -> Vec<String> {
        normalize_argv(
            std::iter::once("exp")
                .chain(args.iter().copied())
                .map(String::from)
                .collect(),
        )
    }

    #[test]
    fn bare_command_lines_get_the_explain_subcommand() {
        assert_eq!(
            norm(&["tar", "-xzvf", "a.tgz"]),
            ["exp", "explain", "tar", "-xzvf", "a.tgz"]
        );
        assert_eq!(
            norm(&["--json", "ls -la"]),
            ["exp", "--json", "explain", "ls -la"]
        );
        assert_eq!(
            norm(&["--manpath", "/x", "ls"]),
            ["exp", "--manpath", "/x", "explain", "ls"]
        );
        assert_eq!(norm(&["--", "-weird"]), ["exp", "explain", "--", "-weird"]);
        assert_eq!(norm(&[]), ["exp", "explain"]);
        assert_eq!(norm(&["--json"]), ["exp", "--json", "explain"]);
    }

    #[test]
    fn subcommands_and_help_pass_through() {
        assert_eq!(
            norm(&["search", "--tool", "rsync", "x"]),
            ["exp", "search", "--tool", "rsync", "x"]
        );
        assert_eq!(
            norm(&["--no-cache", "page", "tar"]),
            ["exp", "--no-cache", "page", "tar"]
        );
        assert_eq!(norm(&["--help"]), ["exp", "--help", "explain"]);
    }
}
