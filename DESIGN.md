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
User files in `$XDG_CONFIG_HOME/exsh/` replace entries per command.

The rule for future failures: a heuristic that fails a golden test
becomes either a general rule in the code or a TOML entry. No inline
`if command == "foo"`.

## Output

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

## Not done yet

- Rendered-text fallback for pages the groff parser cannot follow.
- `help` topic text for builtins when bash(1) is missing.
- `ssh -o` values from ssh_config(5).
- explainshell.com parity check by hand: the site blocks non-browser
  clients from the build host; the golden corpus was checked against the
  fixture page text instead.
