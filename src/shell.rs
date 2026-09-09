//! Shell command-line parsing with tree-sitter-bash. Produces simple
//! commands (name + argument words with byte spans) and shell constructs.

use serde::Serialize;
use thiserror::Error;
use tree_sitter::{Node, Parser};

#[derive(Debug, Error)]
pub enum ShellError {
    #[error("tree-sitter-bash grammar failed to load: {0}")]
    Language(#[from] tree_sitter::LanguageError),
    #[error("parser returned no tree")]
    NoTree,
}

/// Byte range in the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn of(node: Node) -> Self {
        Self {
            start: node.start_byte(),
            end: node.end_byte(),
        }
    }
}

/// One argument word: the value the command would see (quotes removed
/// where that is unambiguous) plus the raw span in the input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    pub value: String,
    pub span: Span,
    /// Word contains an unquoted glob character.
    pub glob: bool,
    /// Word is or contains an expansion (`$x`, `$(...)`, backticks).
    pub expansion: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Construct {
    Pipe,
    PipeBoth,
    And,
    Or,
    Semicolon,
    Background,
    RedirectOut,
    RedirectAppend,
    RedirectIn,
    RedirectErr,
    RedirectErrToOut,
    RedirectDup,
    Heredoc,
    Herestring,
    CommandSubstitution,
    Backtick,
    ProcessSubstitution,
    Subshell,
    Group,
    Assignment,
    Glob,
    Variable,
    Negate,
    Keyword,
    EndOfOptions,
    Stdin,
    Comment,
}

impl Construct {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pipe => "pipe",
            Self::PipeBoth => "pipe_both",
            Self::And => "and",
            Self::Or => "or",
            Self::Semicolon => "semicolon",
            Self::Background => "background",
            Self::RedirectOut => "redirect_out",
            Self::RedirectAppend => "redirect_append",
            Self::RedirectIn => "redirect_in",
            Self::RedirectErr => "redirect_err",
            Self::RedirectErrToOut => "redirect_err_to_out",
            Self::RedirectDup => "redirect_dup",
            Self::Heredoc => "heredoc",
            Self::Herestring => "herestring",
            Self::CommandSubstitution => "command_substitution",
            Self::Backtick => "backtick",
            Self::ProcessSubstitution => "process_substitution",
            Self::Subshell => "subshell",
            Self::Group => "group",
            Self::Assignment => "assignment",
            Self::Glob => "glob",
            Self::Variable => "variable",
            Self::Negate => "negate",
            Self::Keyword => "keyword",
            Self::EndOfOptions => "end_of_options",
            Self::Stdin => "stdin",
            Self::Comment => "comment",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Command {
        name: Word,
        args: Vec<Word>,
        /// `VAR=val` prefixes.
        assignments: Vec<Span>,
    },
    Construct {
        kind: Construct,
        span: Span,
        /// Keyword or operator text, for `Keyword`.
        text: String,
    },
}

/// Parse `input` and list every simple command and shell construct in
/// source order. Commands nested in substitutions and subshells appear
/// after the enclosing construct.
pub fn parse(input: &str) -> Result<Vec<Item>, ShellError> {
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_bash::LANGUAGE.into())?;
    let tree = parser.parse(input, None).ok_or(ShellError::NoTree)?;
    let mut items = Vec::new();
    walk(tree.root_node(), input, &mut items);
    Ok(items)
}

fn push_construct(items: &mut Vec<Item>, kind: Construct, node: Node, input: &str) {
    items.push(Item::Construct {
        kind,
        span: Span::of(node),
        text: input[node.byte_range()].to_string(),
    });
}

fn walk(node: Node, input: &str, items: &mut Vec<Item>) {
    match node.kind() {
        "command" | "declaration_command" | "unset_command" => {
            walk_command(node, input, items);
            return;
        }
        "variable_assignment" => {
            push_construct(items, Construct::Assignment, node, input);
            // Explain substitutions inside the value.
            for child in named_children(node) {
                if child.kind() != "variable_name" {
                    walk_word_inner(child, input, items);
                }
            }
            return;
        }
        "comment" => {
            push_construct(items, Construct::Comment, node, input);
            return;
        }
        "pipeline" => {
            for child in children(node) {
                match child.kind() {
                    "|" => push_construct(items, Construct::Pipe, child, input),
                    "|&" => push_construct(items, Construct::PipeBoth, child, input),
                    _ => walk(child, input, items),
                }
            }
            return;
        }
        "list" => {
            for child in children(node) {
                match child.kind() {
                    "&&" => push_construct(items, Construct::And, child, input),
                    "||" => push_construct(items, Construct::Or, child, input),
                    ";" => push_construct(items, Construct::Semicolon, child, input),
                    "&" => push_construct(items, Construct::Background, child, input),
                    _ => walk(child, input, items),
                }
            }
            return;
        }
        "negated_command" => {
            for child in children(node) {
                if child.kind() == "!" {
                    push_construct(items, Construct::Negate, child, input);
                } else {
                    walk(child, input, items);
                }
            }
            return;
        }
        "redirected_statement" => {
            for child in children(node) {
                walk(child, input, items);
            }
            return;
        }
        "file_redirect" | "heredoc_redirect" | "herestring_redirect" => {
            walk_redirect(node, input, items);
            return;
        }
        "subshell" => {
            push_construct(items, Construct::Subshell, node, input);
        }
        "compound_statement" => {
            push_construct(items, Construct::Group, node, input);
        }
        "command_substitution" => {
            let kind = if input[node.byte_range()].starts_with('`') {
                Construct::Backtick
            } else {
                Construct::CommandSubstitution
            };
            push_construct(items, kind, node, input);
        }
        "process_substitution" => {
            push_construct(items, Construct::ProcessSubstitution, node, input);
        }
        _ => {}
    }
    for child in children(node) {
        if child.kind() == "word" && input[child.byte_range()].contains(['*', '?', '[']) {
            // Globs outside command arguments (`for f in *.log`).
            push_construct(items, Construct::Glob, child, input);
        } else if child.is_named() {
            walk(child, input, items);
        } else if is_keyword(child.kind()) {
            push_construct(items, Construct::Keyword, child, input);
        } else {
            match child.kind() {
                ";" => push_construct(items, Construct::Semicolon, child, input),
                "&" => push_construct(items, Construct::Background, child, input),
                "&&" => push_construct(items, Construct::And, child, input),
                "||" => push_construct(items, Construct::Or, child, input),
                _ => {}
            }
        }
    }
}

fn is_keyword(kind: &str) -> bool {
    matches!(
        kind,
        "for"
            | "in"
            | "do"
            | "done"
            | "if"
            | "then"
            | "else"
            | "elif"
            | "fi"
            | "while"
            | "until"
            | "case"
            | "esac"
            | "select"
            | "function"
            | "time"
            | "coproc"
    )
}

fn walk_redirect(node: Node, input: &str, items: &mut Vec<Item>) {
    let mut kind = Construct::RedirectOut;
    let mut stderr = false;
    let mut target: Option<Node> = None;
    for child in children(node) {
        match child.kind() {
            ">" | ">|" => kind = Construct::RedirectOut,
            ">>" => kind = Construct::RedirectAppend,
            "<" => kind = Construct::RedirectIn,
            "&>" | "&>>" => kind = Construct::RedirectErrToOut,
            ">&" | "<&" => kind = Construct::RedirectDup,
            "<<" | "<<-" => kind = Construct::Heredoc,
            "<<<" => kind = Construct::Herestring,
            "file_descriptor" => stderr = input[child.byte_range()].trim() == "2",
            _ if child.is_named() => target = Some(child),
            _ => {}
        }
    }
    if stderr {
        let dup_to_stdout = kind == Construct::RedirectDup
            && target.is_some_and(|t| input[t.byte_range()].trim() == "1");
        kind = if dup_to_stdout {
            Construct::RedirectErrToOut
        } else {
            Construct::RedirectErr
        };
    }
    push_construct(items, kind, node, input);
    if let Some(t) = target {
        walk_word_inner(t, input, items);
    }
}

fn walk_command(node: Node, input: &str, items: &mut Vec<Item>) {
    let mut name: Option<Word> = None;
    let mut args = Vec::new();
    let mut assignments = Vec::new();
    let mut nested: Vec<Item> = Vec::new();
    let declaration = node.kind() != "command";
    for child in children(node) {
        if !child.is_named() {
            // `export`, `declare`, `unset` keywords are anonymous tokens.
            if declaration && name.is_none() {
                name = Some(word_of(child, input));
            }
            continue;
        }
        match child.kind() {
            "command_name" => {
                let inner = named_children(child).next().unwrap_or(child);
                name = Some(word_of(inner, input));
                walk_word_inner(inner, input, &mut nested);
            }
            "variable_assignment" if declaration => {
                args.push(word_of(child, input));
                for value in named_children(child).skip(1) {
                    walk_word_inner(value, input, &mut nested);
                }
            }
            "variable_assignment" => {
                assignments.push(Span::of(child));
                nested.push(Item::Construct {
                    kind: Construct::Assignment,
                    span: Span::of(child),
                    text: input[child.byte_range()].to_string(),
                });
            }
            "variable_name" if declaration => {
                args.push(word_of(child, input));
            }
            "file_redirect" | "heredoc_redirect" | "herestring_redirect" => {
                walk_redirect(child, input, &mut nested);
            }
            _ => {
                args.push(word_of(child, input));
                walk_word_inner(child, input, &mut nested);
            }
        }
    }
    if let Some(name) = name {
        items.push(Item::Command {
            name,
            args,
            assignments,
        });
    }
    items.extend(nested);
}

/// Constructs and commands nested inside a word (substitutions).
fn walk_word_inner(node: Node, input: &str, items: &mut Vec<Item>) {
    match node.kind() {
        "command_substitution" | "process_substitution" => {
            walk(node, input, items);
        }
        "simple_expansion" | "expansion" => {
            push_construct(items, Construct::Variable, node, input);
        }
        _ => {
            for child in named_children(node) {
                walk_word_inner(child, input, items);
            }
        }
    }
}

fn children<'a>(node: Node<'a>) -> impl Iterator<Item = Node<'a>> {
    let mut cursor = node.walk();
    let kids: Vec<Node<'a>> = node.children(&mut cursor).collect();
    kids.into_iter()
}

fn named_children<'a>(node: Node<'a>) -> impl Iterator<Item = Node<'a>> {
    let mut cursor = node.walk();
    let kids: Vec<Node<'a>> = node.named_children(&mut cursor).collect();
    kids.into_iter()
}

fn word_of(node: Node, input: &str) -> Word {
    let mut value = String::new();
    let mut glob = false;
    let mut expansion = false;
    unquote(node, input, &mut value, &mut glob, &mut expansion);
    Word {
        value,
        span: Span::of(node),
        glob,
        expansion,
    }
}

fn unquote(node: Node, input: &str, out: &mut String, glob: &mut bool, expansion: &mut bool) {
    let raw = &input[node.byte_range()];
    match node.kind() {
        "word" | "number" | "test_operator" | "extglob_pattern" => {
            if raw.contains(['*', '?', '[']) {
                *glob = true;
            }
            out.push_str(&unescape_word(raw));
        }
        "raw_string" => {
            out.push_str(raw.trim_start_matches('\'').trim_end_matches('\''));
        }
        "ansi_c_string" => {
            out.push_str(raw.trim_start_matches("$'").trim_end_matches('\''));
        }
        "string" => {
            let mut any = false;
            for child in named_children(node) {
                any = true;
                match child.kind() {
                    "string_content" => {
                        out.push_str(&unescape_dq(&input[child.byte_range()]));
                    }
                    _ => {
                        *expansion = true;
                        out.push_str(&input[child.byte_range()]);
                    }
                }
            }
            if !any {
                out.push_str(raw.trim_start_matches('"').trim_end_matches('"'));
            }
        }
        "concatenation" => {
            for child in named_children(node) {
                unquote(child, input, out, glob, expansion);
            }
        }
        "simple_expansion"
        | "expansion"
        | "command_substitution"
        | "process_substitution"
        | "arithmetic_expansion" => {
            *expansion = true;
            out.push_str(raw);
        }
        _ => out.push_str(raw),
    }
}

fn unescape_word(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(n) = chars.next() {
                out.push(n);
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn unescape_dq(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && matches!(chars.peek(), Some('"' | '\\' | '$' | '`')) {
            out.push(chars.next().expect("peeked"));
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands(input: &str) -> Vec<(String, Vec<String>)> {
        parse(input)
            .expect("parse")
            .into_iter()
            .filter_map(|i| match i {
                Item::Command { name, args, .. } => {
                    Some((name.value, args.into_iter().map(|a| a.value).collect()))
                }
                _ => None,
            })
            .collect()
    }

    fn constructs(input: &str) -> Vec<(Construct, String)> {
        parse(input)
            .expect("parse")
            .into_iter()
            .filter_map(|i| match i {
                Item::Construct { kind, text, .. } => Some((kind, text)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn quoted_arguments_lose_their_quotes() {
        let cmds = commands("grep -rn --include='*.rs' \"foo bar\" .");
        assert_eq!(
            cmds,
            vec![(
                "grep".to_string(),
                vec![
                    "-rn".into(),
                    "--include=*.rs".into(),
                    "foo bar".into(),
                    ".".into()
                ]
            )]
        );
    }

    #[test]
    fn spans_cover_the_raw_text_including_quotes() {
        let input = "grep --include='*.rs' foo";
        let items = parse(input).expect("parse");
        let Item::Command { args, .. } = &items[0] else {
            panic!("first item is the command");
        };
        assert_eq!(
            &input[args[0].span.start..args[0].span.end],
            "--include='*.rs'"
        );
    }

    #[test]
    fn pipelines_lists_and_redirects_become_constructs() {
        let c = constructs("git log --oneline | head -n 5 > out.txt && echo ok; ls &");
        let kinds: Vec<Construct> = c.iter().map(|(k, _)| *k).collect();
        assert_eq!(
            kinds,
            vec![
                Construct::Pipe,
                Construct::RedirectOut,
                Construct::And,
                Construct::Semicolon,
                Construct::Background
            ]
        );
    }

    #[test]
    fn escaped_semicolon_is_an_argument_not_a_separator() {
        let cmds = commands(r"find . -name '*.log' -exec rm {} \;");
        assert_eq!(
            cmds[0].1,
            vec![".", "-name", "*.log", "-exec", "rm", "{}", ";"]
        );
        assert!(constructs(r"find . -exec rm {} \;").is_empty());
    }

    #[test]
    fn stderr_redirects_are_classified() {
        let c = constructs("cmd 2>&1 2>err.log >>log <in.txt");
        let kinds: Vec<Construct> = c.iter().map(|(k, _)| *k).collect();
        assert_eq!(
            kinds,
            vec![
                Construct::RedirectErrToOut,
                Construct::RedirectErr,
                Construct::RedirectAppend,
                Construct::RedirectIn
            ]
        );
    }

    #[test]
    fn substitutions_yield_nested_commands() {
        let cmds = commands("echo $(ls -a) `date`");
        let names: Vec<&str> = cmds.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["echo", "ls", "date"]);
        let kinds: Vec<Construct> = constructs("echo $(ls -a) `date`")
            .iter()
            .map(|(k, _)| *k)
            .collect();
        assert_eq!(
            kinds,
            vec![Construct::CommandSubstitution, Construct::Backtick]
        );
    }

    #[test]
    fn declaration_builtins_are_commands_with_their_assignments_as_args() {
        let cmds = commands("export FOO=1 BAR; unset BAZ");
        assert_eq!(
            cmds[0],
            (
                "export".to_string(),
                vec!["FOO=1".to_string(), "BAR".to_string()]
            )
        );
        assert_eq!(cmds[1], ("unset".to_string(), vec!["BAZ".to_string()]));
    }

    #[test]
    fn assignment_prefix_and_globs_are_flagged() {
        let items = parse("FOO=1 ls *.rs").expect("parse");
        let Item::Command {
            args, assignments, ..
        } = &items[0]
        else {
            panic!("command first");
        };
        assert_eq!(assignments.len(), 1);
        assert!(args[0].glob, "*.rs is a glob");
    }
}
