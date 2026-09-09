# Design notes

Decisions that are not obvious from the code, with the reason each was
made. Update this file when a decision changes.

## Data model

The unit of explanation is `(input byte span) -> (page, zone, paragraph)`.
Spans come from the tree-sitter CST and are never re-derived from text.
Sub-word spans exist for short-option groups (`-xzvf` gives four spans)
and only when the raw input equals the unquoted value; a quoted option
word gets one span.

`Page { zones: [Zone { kind, title, paragraphs: [Paragraph { tag, text,
option }] }] }` is the same type before and after the cache. Provenance in
the output is `(name, section, path, zone title, paragraph ordinal)`, so
the cache needs no surrogate ids in the domain type.

Zone kinds are a closed enum (`ZoneKind::from_title`) plus the raw title.
Subsections get `PARENT / SUB` titles and inherit the parent's kind unless
the parent is `Other`. This is why `grep -r` reports
`OPTIONS / File and Directory Selection`.

## Extraction

groff source is parsed directly instead of rendering with `man`/`mandoc`
and splitting on indentation. Reasons: the macros carry structure that
rendered text loses (`.TP` says "this is a tagged paragraph"; `.It Fl o
Ar option` says "flag with a required argument"), and the extractor
therefore needs no heuristics about column widths. The rendered-text
fallback from the brief is not implemented; nothing in the fixture set
needed it. It stays on the list for pages that define their own macros.

The preprocessor (`groff/lines.rs`) handles the parts of troff that
change which lines exist: comments, `\` continuations, `.if`/`.ie`/`.el`
with `\{ \}` blocks (evaluated as nroff on groff), `.de`/`.ig` blocks
(skipped), `.ds` strings. Everything else is left to the two extractors.

Paragraph boundaries: a `.TP`/`.IP`/`.It` starts a new paragraph at the
top level; nested inside `.RS` or a nested `.Bl` it starts a new one only
if its tag parses as an option. This one rule handles GNU pages (options
at top level), docbook output (`.PP tag`, `.RS 4`, body, `.RE`), docker
pages (`.PP tag` then indented body), and nested value lists such as
grep's `--color` WHEN values, which stay inside their option paragraph.

Consecutive tags with no body between them merge into one paragraph
(`.TQ`, ssh's four `.It Fl L` forms). Option spellings are deduplicated.

mdoc `.It` tags are rendered to text and then parsed by the same tag
parser as man(7) tags. The alternative, building the option spec from
the macro tokens, would be more precise (`Cm all` versus `Ar name`) but
would mean two parsers for one concept. The rendering keeps enough
structure: `Fl` scopes over following words, `Op`/`Oo Oc` give brackets,
`Sm off` glues, `Xo`/`Xc` continue a tag across lines.

Tag parser rules (`optspec.rs`): `-x` is a short; `--long`, `-name`,
`+x`, and `key=` are longs; `=ARG` and a following bare word are
required arguments; `[=ARG]` and `[ARG]` are optional; `[bind_address:]port`
is required because it does not end with `]`; `;`, `+`, `{}` after an
argument are ignored (find). A tag that starts with a bare word is not an
option, but the tag is kept so `systemctl start` can be looked up.

## Resolution

`man -w` is reimplemented rather than shelled out so tests can point the
resolver at fixtures and so the tool works where `man` is absent. The
manpath is `$MANPATH` (with empty components meaning "insert the system
list"), else `$PATH`-derived `../share/man` and `../man` directories plus
the four system roots. `$MANSECT` sets the section order; the default is
man-db's. `.so` redirects resolve relative to the manpath root and to the
page's own directory.

## Cache

SQLite with the bundled feature and FTS5. Tables follow the brief with
one addition: `paragraphs.tag`, so subcommand words and bare BSD option
letters can be found after a reload. The FTS table is standalone (not
external-content) with `page_name`, `page_section`, `zone_kind`,
`zone_title`, `paragraph_id` as unindexed columns, so scoped searches are
one query. Rows for a page are deleted and reinserted on mtime or hash
change. `PRAGMA user_version` holds `store::SCHEMA_VERSION`; a mismatch
drops every table, because pages extracted by an older tag parser are
stale even though their files did not change. Bump the constant with any
change to extraction or tag parsing.

## Matcher

Lookup order for a word: `--` and `-` first; exec-style options (from
TOML); `--long[=val]` including unique-prefix abbreviations; a whole-word
single-dash long such as `-name`; otherwise a short group. Words with `=`
and no dash try the `key=` grammar. Operands go through the command's
operand patterns (chmod modes) and then to the SYNOPSIS at low confidence.

Preference when the same spelling is documented twice: the OPTIONS zone
wins over any other zone; otherwise the first occurrence in page order.
find(1) documents `-name` both under TESTS and in later prose; the TESTS
entry comes first and wins.

Unknown options default to no argument. This is the safer failure: a
wrongly consumed operand hides a whole word, a wrongly separate one only
lowers confidence on that word.

## Special cases are data

`knowledge/commands.toml` declares wrappers (`wraps`, with
`operands_before_command` for `timeout DURATION` and `skip_assignments`
for `env`), exec options with terminators (find), subcommand page
templates (`git-{sub}`), in-page subcommand zones (systemctl), legacy
bundles (tar), bare shorts (ps), operand patterns, and arity overrides.
`knowledge/shell.toml` holds the text for shell constructs and keywords.
User files in `$XDG_CONFIG_HOME/exp/` replace entries per command.

The rule for future failures: a heuristic that fails a golden test
becomes either a general rule in the code or a TOML entry. No inline
`if command == "foo"`.

## Output

Four formats share one row model (`render::rows`): a footnote number,
the tokens that share it, the source, the option tag, and the body.
`pretty` (default) draws the highlighted line and ruler, then a box table
wrapped to the terminal width with long bodies cut at twelve lines and a
pointer to `--format text`. `text` is the ruler plus plain footnotes with
a blank line between them. `markdown` flattens each body to one table
cell. `json` is unchanged and remains the snapshot format.

Search categories (`knowledge/categories.toml`) are plain lists of page
names; a trailing `*` is a prefix pattern for subcommand pages. They
resolve to a `page_name IN (...) OR LIKE ...` clause, so a category
search is one query. Users extend or replace categories in
`$XDG_CONFIG_HOME/exp/categories.toml`.

Text output prints the input, then a ruler with each span's footnote
number under its start column. Numbers that would collide wrap to the
next ruler line. Only innermost spans are coloured; enclosing spans
(a `$( )` around a command) still get a ruler mark. Footnotes share a
number when they point at the same paragraph. Multi-line input falls back
to a `span  [n]` list.

JSON is the snapshot format: `spans` carry offsets, kind, confidence and
a footnote number; `footnotes` carry the source. Paths are absolute and
are redacted in snapshots.

## Page identity

A page is named after the file it was resolved from, not its `.TH` line.
`docker-run.1` says `.TH DOCKER`; keying by `.TH` merged its footnotes
with docker(1). `builtins.1` is a `.so` redirect to bash(1); the resolved
name (`builtins`) differs from the command (`cd`), which is the signal to
look the command up as a tagged paragraph instead of a page.

## Keys inside option arguments

`ssh -o Key=value`, `mount -o a,b`, and `git -c key=val` share one shape:
an option argument is a separator-joined list of items whose keys are
tagged paragraphs in some page. `arg_lookups` in `commands.toml` names
the option, the page, and the separator. The matcher records a span for
each key (only when the word is unquoted, so byte offsets are exact) and
the explainer resolves the page and looks the key up as a tag anywhere in
it, case-insensitively, exact case preferred. The whole argument keeps
its span to the option paragraph; the key spans nest inside it.

## Builtins

A command without a page of its own is looked up as a bare-word tag in
the zone named by `[builtins]` in `commands.toml` (bash(1), SHELL BUILTIN
COMMANDS). The whole builtin paragraph is the explanation for the command
and each of its arguments at medium confidence; bash(1) documents builtin
options in prose, so per-option matching would need a different
extractor. Commands with a real page (coreutils `echo`, `printf`, `test`)
keep using it, which is also what explainshell does.

## fish completions as evidence

`complete -c tool -s x -r` means `-x` takes an argument. Fish files are
mined when present (system and user completion directories) and used only
to upgrade `none` to `required`; an argument the page documents is never
overridden. The rules are applied at match time, not stored in the cache,
so a changed completion file needs no cache invalidation.

## Mutation testing

`cargo mutants -f src/matcher.rs -f src/optspec.rs` is the full-tier
check that the matcher tests bite. It runs locally before a release and
in a separate weekly/on-demand workflow, not on every push: the hosted
runners cancelled it mid-run three times for no reason they reported,
and a red shard on every push made the fast tier look broken. The guards
that once produced equivalent mutants (`len() > 2` after `--` was
already handled, and so on) were removed rather than excluded, so a
surviving mutant is a missing test, full stop.

## Extraction health, measured

`exp index --all --report` over this Fedora host (2026-09-08, 21,716
pages) after the survey-driven fixes:

| check | pages | what they are |
| --- | --- | --- |
| listed on disk but unreadable or unresolvable | 7 | corrupt gzip (Java), `.so` to pages that no longer exist |
| no NAME zone | 21 | Sphinx/pandoc docs that start with prose, stap function stubs |
| fewer than two paragraphs | 12 | pod2man stubs that really are one paragraph |
| sections 1/8 with options in SYNOPSIS but no option paragraph | 154 | options described in prose (attr, cups, devlink, clevis) |

Before the fixes the first three rows were 8,586, 287 and 278: the
resolver did not know suffixed sections (`3ssl`, `3const`), the macro
definition terminator written as `.  .` swallowed every asciidoctor page,
and `.sp`-separated tags (util-linux) never became paragraphs. The
remaining rows are not parser failures, so the rendered-text fallback
from the brief is shelved: rendering would not invent structure that the
source does not have. Re-run the report after upgrading the extractor;
the numbers above are the baseline.

## Not done yet

- Rendered-text fallback for pages the groff parser cannot follow
  (shelved; see the measurements above).
- `help` topic text for builtins when bash(1) is missing.
- explainshell.com parity check by hand: the site blocks non-browser
  clients from the build host; the golden corpus was checked against the
  fixture page text instead.
