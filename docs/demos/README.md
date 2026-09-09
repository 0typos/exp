# Demos

One narrated [asciinema](https://asciinema.org) recording per tutorial
section, each also rendered to a GIF by [`agg`](https://github.com/asciinema/agg).
Play a cast at its original pace:

```console
asciinema play docs/demos/01-explain.cast
```

| cast | tutorial section |
|---|---|
| `01-explain` | 1. A first explanation: grouped shorts, arguments, wrappers |
| `02-pipeline` | 2. Shell grammar and `find -exec` |
| `03-ugly-tail` | 3. Non-getopt grammars and keys inside arguments |
| `04-formats` | 4. Text, markdown, and JSON output |
| `05-search` | 5. Searching the corpus by tool and category |

## Re-recording

```console
cargo build --release
docs/demos/record            # every demo, casts and gifs
docs/demos/record 03 05      # a subset
docs/demos/record --no-gif   # casts only
docs/demos/record --render   # re-render gifs from the existing casts
```

Needs `asciinema` and `agg` (`cargo install --locked agg`), plus `jq`
for demo 04. Recordings run against the vendored fixture pages under
`tests/fixtures/`, never the host manpath, so they are reproducible on
any machine. Each `# comment` is typed and held for `COMMENT_PAUSE`;
commands are typed at `TYPE_DELAY` per character, held `PRE_RUN`, run,
then held `POST_RUN`. Idle gaps are capped at `IDLE_LIMIT`. The terminal
is 100x34. Casts and GIFs are generated, not hand-edited.
