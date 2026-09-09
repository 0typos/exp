//! Line-level roff preprocessing: comments, continuations, conditionals,
//! macro definitions, string definitions, and request argument splitting.

use super::text::{self, Strings};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    /// A request or macro call: `.TP 4` becomes `Request { name: "TP", args: ["4"] }`.
    /// Args have escapes rendered.
    Request { name: String, args: Vec<String> },
    /// A text line with escapes rendered.
    Text(String),
}

/// Preprocess a whole page into logical lines. Conditionals are evaluated
/// as nroff on groff (`n` true, `t` false, `\n(.g` true, unknown registers 0).
pub fn preprocess(src: &str) -> Vec<Line> {
    let mut pre = Pre {
        strings: Strings::default(),
        out: Vec::new(),
        blocks: Vec::new(),
        last_ie: true,
        skipping_definition: false,
    };
    for line in join_continuations(src) {
        pre.line(&line);
    }
    pre.out
}

struct Pre {
    strings: Strings,
    out: Vec<Line>,
    /// Stack of open `\{` blocks: true = emitting, false = skipping.
    blocks: Vec<bool>,
    last_ie: bool,
    /// Inside `.de`/`.ig` until a line that is exactly `..`.
    skipping_definition: bool,
}

impl Pre {
    fn line(&mut self, line: &str) {
        if self.skipping_definition {
            // `..` ends a definition; asciidoctor writes it as `.  .`.
            if control_body(line).map(str::trim) == Some(".") {
                self.skipping_definition = false;
            }
            return;
        }
        if self.blocks.last() == Some(&false) {
            let opens = line.matches("\\{").count();
            let closes = line.matches("\\}").count();
            for _ in 0..opens {
                self.blocks.push(false);
            }
            for _ in 0..closes {
                self.blocks.pop();
            }
            return;
        }
        let Some(body) = control_body(line) else {
            if !is_comment_only(line) {
                let rendered = text::render(line, &self.strings);
                self.out.push(Line::Text(rendered));
            }
            return;
        };
        self.control(body);
    }

    /// Handle the body of a control line (after the leading `.`).
    fn control(&mut self, body: &str) {
        let body = body.trim_start();
        if body.starts_with("\\\"") || body.starts_with("\\#") || body.is_empty() {
            return;
        }
        if let Some(rest) = body.strip_prefix("\\}") {
            self.blocks.pop();
            let rest = rest.trim_start();
            if rest.is_empty() {
                return;
            }
            return self.control(rest);
        }
        let (name, rest) = split_name(body);
        match name {
            "de" | "de1" | "am" | "am1" | "ig" => self.skipping_definition = true,
            "ds" | "ds1" | "as" => {
                let (sname, value) = split_name(rest.trim_start());
                let value = value.trim_start();
                let value = value.strip_prefix('"').unwrap_or(value);
                let rendered = text::render(value, &self.strings);
                self.strings.define(sname, &rendered);
            }
            "if" | "ie" => {
                let (cond, then) = split_condition(rest.trim_start());
                let truth = eval_condition(cond);
                if name == "ie" {
                    self.last_ie = truth;
                }
                self.branch(truth, then);
            }
            "el" => {
                let truth = !self.last_ie;
                self.branch(truth, rest);
            }
            _ => {
                let closes = rest.matches("\\}").count();
                let rest = rest.replace("\\}", "");
                self.out.push(request(name, &rest, &self.strings));
                for _ in 0..closes {
                    self.blocks.pop();
                }
            }
        }
    }

    fn branch(&mut self, truth: bool, then: &str) {
        let then = then.trim_start();
        if let Some(inner) = then.strip_prefix("\\{") {
            self.blocks.push(truth);
            let inner = inner.trim_start();
            if truth && !inner.is_empty() {
                self.line(inner);
            }
            return;
        }
        if !truth || then.is_empty() {
            return;
        }
        self.line(then);
    }
}

fn request(name: &str, rest: &str, strings: &Strings) -> Line {
    let args = split_args(rest)
        .into_iter()
        .map(|a| text::render(&a, strings))
        .collect();
    Line::Request {
        name: name.to_string(),
        args,
    }
}

/// The body of a control line (after `.` or `'`), or None for text lines.
fn control_body(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    trimmed
        .strip_prefix('.')
        .or_else(|| trimmed.strip_prefix('\''))
        .map(str::trim_start)
}

fn is_comment_only(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("\\\"") || t.starts_with("\\#")
}

fn split_name(body: &str) -> (&str, &str) {
    let end = body.find(|c: char| c.is_whitespace()).unwrap_or(body.len());
    (&body[..end], &body[end..])
}

/// Split `cond rest` for `.if`/`.ie`. Conditions can be `n`, `t`, `!n`,
/// `\n(.g`, `\n[BA]`, `'a'b'` string comparisons, or numeric expressions.
fn split_condition(s: &str) -> (&str, &str) {
    if s.starts_with('\'') {
        // 'str1'str2' comparison: three quotes
        let mut count = 0;
        for (idx, c) in s.char_indices() {
            if c == '\'' {
                count += 1;
                if count == 3 {
                    return (&s[..=idx], &s[idx + 1..]);
                }
            }
        }
        return (s, "");
    }
    let mut depth = 0i32;
    for (idx, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ' ' | '\t' if depth <= 0 => return (&s[..idx], &s[idx..]),
            _ => {}
        }
    }
    (s, "")
}

fn eval_condition(cond: &str) -> bool {
    let (neg, c) = match cond.strip_prefix('!') {
        Some(rest) => (true, rest),
        None => (false, cond),
    };
    let value = match c {
        "n" => true,
        "t" | "v" | "e" | "o" => false,
        _ if c.starts_with('\'') => {
            let parts: Vec<&str> = c.trim_matches('\'').split('\'').collect();
            parts.len() == 2 && parts[0] == parts[1]
        }
        _ => eval_number(c) != 0,
    };
    value != neg
}

fn eval_number(expr: &str) -> i64 {
    let e = expr.trim();
    if e.starts_with("\\n(.g") || e.starts_with("\\n[.g]") {
        return 1;
    }
    if e.starts_with("\\n") {
        // Unknown register: 0. Expressions like `\n(BA` or `\n[foo]>0`.
        return 0;
    }
    e.parse::<i64>().unwrap_or(0)
}

/// Join lines ending in an odd number of backslashes with the next line.
fn join_continuations(src: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut pending: Option<String> = None;
    for line in src.lines() {
        let mut current = match pending.take() {
            Some(mut p) => {
                p.push_str(line);
                p
            }
            None => line.to_string(),
        };
        let trailing = current.chars().rev().take_while(|&c| c == '\\').count();
        if trailing % 2 == 1 {
            current.pop();
            pending = Some(current);
        } else {
            out.push(current);
        }
    }
    if let Some(p) = pending {
        out.push(p);
    }
    out
}

/// Split request arguments on whitespace with `"` quoting; `""` inside a
/// quoted arg is a literal quote.
pub fn split_args(s: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut chars = s.trim().chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        let mut arg = String::new();
        if c == '"' {
            chars.next();
            loop {
                match chars.next() {
                    None => break,
                    Some('"') => {
                        if chars.peek() == Some(&'"') {
                            chars.next();
                            arg.push('"');
                        } else {
                            break;
                        }
                    }
                    Some(ch) => arg.push(ch),
                }
            }
        } else {
            while let Some(&ch) = chars.peek() {
                if ch.is_whitespace() {
                    break;
                }
                arg.push(ch);
                chars.next();
                // `\ ` is an unpaddable space, not an argument separator.
                if ch == '\\' {
                    if let Some(next) = chars.next() {
                        arg.push(next);
                    }
                }
            }
        }
        args.push(arg);
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(name: &str, args: &[&str]) -> Line {
        Line::Request {
            name: name.into(),
            args: args.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn quoted_args_and_escapes_split_correctly() {
        let lines = preprocess(".IP \"\\-exec \\fIcommand\\fR ;\" 4\nbody");
        assert_eq!(
            lines,
            vec![
                req("IP", &["-exec command ;", "4"]),
                Line::Text("body".into())
            ]
        );
    }

    #[test]
    fn escaped_space_stays_inside_one_argument() {
        let lines = preprocess(".BI \\-o \\ format");
        assert_eq!(lines, vec![req("BI", &["-o", " format"])]);
    }

    #[test]
    fn continuation_lines_join_before_parsing() {
        let lines = preprocess("\\fBtar\\fR {x}\\\n[y]\n");
        assert_eq!(lines, vec![Line::Text("tar {x}[y]".into())]);
    }

    #[test]
    fn nroff_branch_of_ie_el_is_taken_and_troff_branch_dropped() {
        let src = ".ie n .ds Aq \\(aq\n.el .ds Aq '\n.if t .B never\n.if n .B yes\n.ie t \\{\\\n.B no\n.\\}\n.el \\{\\\n.B also\n.\\}";
        let lines = preprocess(src);
        assert_eq!(lines, vec![req("B", &["yes"]), req("B", &["also"])]);
    }

    #[test]
    fn macro_definitions_and_comments_are_skipped() {
        let src = ".de Foo\n.B inside\n..\n.\\\" comment\n'\\\" t\n.TH X 1\ntext";
        let lines = preprocess(src);
        assert_eq!(
            lines,
            vec![req("TH", &["X", "1"]), Line::Text("text".into())]
        );
    }

    #[test]
    fn indented_definition_terminator_ends_the_block() {
        let src = ".if n \\{\\\n.  am URL\n.    ad l\n.  .\n.\\}\n.SH \"NAME\"\ncal";
        let lines = preprocess(src);
        assert_eq!(lines, vec![req("SH", &["NAME"]), Line::Text("cal".into())]);
    }

    #[test]
    fn defined_strings_expand_in_later_text() {
        let lines = preprocess(".ds Nm prog\nrun \\*(Nm now");
        assert_eq!(lines, vec![Line::Text("run prog now".into())]);
    }
}
