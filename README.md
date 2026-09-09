# exp

Explain a shell command line from the man pages installed on this machine.
Every token is matched to the paragraph that documents it. No network, no
model, no bundled database: the answer describes the version of each tool
you actually have.

```
$ exp 'tar -xzvf a.tgz'
tar -xzvf a.tgz
1   2 3 5 5
       4

[1] tar(1) §NAME — tar - an archiving utility
[2] tar(1) §DESCRIPTION / Operation mode — -x, --extract, --get
    Extract files from an archive. Arguments are optional. When given, they
    specify names of the archive members to be extracted.
[3] tar(1) §OPTIONS / Compression options — -z, --gzip, --gunzip, --ungzip
    Filter the archive through gzip(1).
[4] tar(1) §OPTIONS / Informative output — -v, --verbose
    Verbosely list files processed. ...
[5] tar(1) §OPTIONS / Device selection and switching — -f, --file=ARCHIVE
    Use archive file or device ARCHIVE. ...
```

The numbers under the command line are footnotes. Several spans can share
a footnote (an option and the argument it consumes both point at the same
paragraph). Spans are underlined and coloured on a terminal.

## Install

```
cargo install --path .
```

Requires a Rust toolchain. SQLite is bundled. Pages compressed with xz,
bzip2, or zstd are decompressed through the matching command line tool;
gzip is handled in-process.

## Usage

```
exp 'git log --oneline | head -n 5 > out.txt'
exp -- find . -name '*.log' -exec rm {} \;
fc -ln -1 | exp                          # explain the previous command
exp --json 'rsync -avz --delete src/ dst/'
exp page rsync                           # dump what was extracted from rsync(1)
exp index --all --report                 # warm the cache; list pages whose extraction looks incomplete
exp search --tool rsync checksum         # search option paragraphs
exp search --all --zone any --regex 'delet(e|ion)'
```

Quoting the whole command line is the reliable form. Unquoted words also
work, but flags that exp itself understands (`--json`, `--no-color`)
must come before the command line or after `--`.

Flags:

| flag | meaning |
| --- | --- |
| `--format pretty\|text\|json\|markdown` | `pretty` (default) is the highlighted line plus a table; `text` is the line, a ruler, and plain footnotes; `markdown` is a table for notes and issues |
| `--json` | shorthand for `--format json`: spans with byte offsets, footnotes with full provenance |
| `--no-color`, `--color=never|always|auto`, `NO_COLOR` | colour control; auto detects a tty |
| `--manpath DIR` | search only this manual root (repeatable) |
| `--cache FILE`, `--no-cache` | cache location, or skip the cache |

## How it works

1. `tree-sitter-bash` parses the line. Byte ranges from the tree are the
   spans in the output.
2. For each simple command, the page is resolved with `man -w` semantics
   (`$MANPATH`, or `$PATH`-derived roots plus the system defaults; the
   `$MANSECT` order). `.so` redirects are followed.
3. The groff source is parsed directly. man(7) pages: `.SH`/`.SS` become
   zones, `.TP`/`.IP`/`.HP` and docbook-style `.PP` + `.RS` blocks become
   tagged paragraphs. mdoc(7) pages: `.Sh`/`.Ss`, `.Bl -tag` with
   `.It Fl ...` items. Tags are parsed into option specs (short and long
   spellings, argument policy, argument name).
4. Extracted pages are cached in SQLite (`$XDG_CACHE_HOME/exp/cache.sqlite`)
   with an FTS5 index; a page is re-extracted when its mtime or hash changes.
5. The matcher walks the argument words: grouped shorts, `--opt=val`,
   `--opt val`, `-oVAL`, unique long-option abbreviations, `--`, lone `-`.
   Unmatched words fall back to the SYNOPSIS at low confidence.
6. Special knowledge is data in `knowledge/*.toml` (wrappers such as
   `sudo`/`xargs`/`find -exec`, subcommand routing for `git`/`docker`/
   `systemctl`, legacy `tar xzvf`, BSD `ps aux`, chmod modes, arity
   overrides, where builtins live). Drop a `commands.toml` or `shell.toml`
   in `$XDG_CONFIG_HOME/exp/` to override entries per command.
7. Option arguments that are lists of keys (`ssh -o StrictHostKeyChecking=no`,
   `mount -o noexec`, `git -c core.fileMode=false`) get a second span per
   key, explained from the page that documents the keys (ssh_config(5),
   mount(8), git-config(1)). Declared per option in `commands.toml`.
8. Bash builtins (`cd`, `export`, `source`, ...) with no page of their own
   are explained from the SHELL BUILTIN COMMANDS section of bash(1).
9. If fish completions are installed, `complete -c tool -s x -r` lines
   fill in argument policies for options whose page text omits the
   argument. They never override what the page says.

See [DESIGN.md](DESIGN.md) for decisions and their reasons.

## Search

`exp search` queries whatever has been indexed (explain indexes pages as a
side effect; `exp index` does it ahead of time).

```
$ exp search --tool rsync checksum
rsync(1) §OPTIONS  -c, --checksum — --[checksum], -c
rsync(1) §OPTIONS  --checksum-seed — --[checksum]-seed=NUM
rsync(1) §OPTIONS — …can be customized by setting the environment variable RSYNC_[checksum]_LIST…
```

Scope with `--tool NAME` (repeatable), `--category NAME`, or `--all`;
pick a zone with `--zone options|description|synopsis|examples|any`
(default `options`). Match modes: FTS5 (default), `--regex`, `--fuzzy`.

Categories group tools so one search covers, say, every archive or
network tool. `exp categories` lists them; a member ending in `*` matches
every page with that prefix (`git-*`). Add your own in
`$XDG_CONFIG_HOME/exp/categories.toml`:

```toml
[categories]
backup = ["restic", "borg", "rsync", "tar"]
```

```
$ exp search --category archive 'exclude'
tar(1) §OPTIONS / File name transformations  --exclude=PATTERN — --[exclude]=PATTERN
...
```

## Status

| milestone | state |
| --- | --- |
| M0 skeleton, parse, page resolution, `exp page` | done |
| M1 extraction (man7 + mdoc7), SQLite cache, single-command matcher | done |
| M2 full shell grammar, wrapper recursion, subcommand routing | done |
| M3 ugly-tail golden corpus (dd, legacy tar, ps BSD/GNU, chmod modes, find expressions, ssh -o) | done; `tests/golden/corpus.txt`, checked against page text (explainshell.com was unreachable from the build host, see the corpus header) |
| M4 search, bulk index, bash builtins, fish completion mining | done |
| Stretch: ratatui mode, opt-in archive fetch | not started |

## Tests

```
cargo test                      # fast tier: unit, snapshots, golden corpus, property tests
INSTA_UPDATE=always cargo test  # accept changed snapshots after reviewing them
cargo mutants -f src/matcher.rs -f src/optspec.rs   # full tier: do the tests bite?
```

Tests never read the host manpath. `tests/fixtures/man/` holds vendored
pages (GNU man(7) pages from coreutils, tar, rsync, grep, findutils, git,
procps; mdoc(7) pages from OpenSSH, sudo, file). Each page keeps its
upstream licence.

## Non-goals

Web UI, daemon mode, fetching pages over the network, LLM integration,
Windows.
