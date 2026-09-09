//! mdoc(7) extraction: `.Sh`/`.Ss` zones, `.Bl -tag` lists with `.It Fl`
//! items, and rendering of the inline semantic macros to plain text.

use super::lines::Line;
use super::para::Builder;
use crate::page::Page;

const MACROS: &[&str] = &[
    "Ad", "An", "Ao", "Ac", "Ap", "Aq", "Ar", "At", "Bc", "Bd", "Bf", "Bk", "Bl", "Bo", "Bq",
    "Bro", "Brc", "Brq", "Bsx", "Bt", "Bx", "Cd", "Cm", "D1", "Dc", "Dd", "Dl", "Do", "Dq", "Dt",
    "Dv", "Dx", "Ec", "Ed", "Ef", "Ek", "El", "Em", "En", "Eo", "Er", "Es", "Ev", "Ex", "Fa", "Fc",
    "Fd", "Fl", "Fn", "Fo", "Fr", "Ft", "Fx", "Hf", "Ic", "In", "It", "Lb", "Li", "Lk", "Lp", "Ms",
    "Mt", "Nd", "Nm", "No", "Ns", "Nx", "Oc", "Oo", "Op", "Os", "Ot", "Ox", "Pa", "Pc", "Pf", "Po",
    "Pp", "Pq", "Qc", "Ql", "Qo", "Qq", "Re", "Rs", "Rv", "Sc", "Sh", "Sm", "So", "Sq", "Ss", "St",
    "Sx", "Sy", "Ta", "Tn", "Ud", "Ux", "Va", "Vt", "Xc", "Xo", "Xr", "%A", "%B", "%D", "%I", "%J",
    "%N", "%O", "%P", "%Q", "%R", "%T", "%U", "%V",
];

fn is_macro(tok: &str) -> bool {
    MACROS.contains(&tok)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListKind {
    Tagged,
    Bulleted,
    Column,
}

#[derive(Debug)]
struct State {
    name: String,
    lists: Vec<ListKind>,
    /// Tag under construction for `.It ... Xo` continued lines.
    xo_tag: Option<String>,
    sm: bool,
    in_ref: bool,
}

pub fn extract(lines: &[Line]) -> Page {
    let mut b = Builder::default();
    let mut st = State {
        name: String::new(),
        lists: Vec::new(),
        xo_tag: None,
        sm: true,
        in_ref: false,
    };
    for line in lines {
        match line {
            Line::Text(t) => {
                if st.in_ref {
                    continue;
                }
                if st.xo_tag.is_some() {
                    push_inline(&mut b, &mut st, t);
                } else {
                    b.push_text(t);
                }
            }
            Line::Request { name, args } => {
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                handle_request(&mut b, &mut st, name, &args);
            }
        }
    }
    let mut page = b.finish_page();
    if page.name.is_empty() {
        page.name = st.name.to_lowercase();
    }
    page
}

fn handle_request(b: &mut Builder, st: &mut State, name: &str, args: &[&str]) {
    if st.in_ref {
        if name == "Re" {
            st.in_ref = false;
        }
        return;
    }
    match name {
        "Dt" => {
            b.page.name = args.first().unwrap_or(&"").to_lowercase();
            b.page.section = args.get(1).unwrap_or(&"").to_string();
        }
        "Dd" | "Os" => {}
        "Sh" => b.open_zone(&args.join(" "), false),
        "Ss" => b.open_zone(&args.join(" "), true),
        "Pp" | "Lp" => {
            if st.lists.is_empty() {
                b.plain_paragraph();
            } else {
                b.newline();
            }
        }
        "Bl" => {
            let kind = match args.first().copied() {
                Some("-bullet" | "-dash" | "-hyphen" | "-enum" | "-item") => ListKind::Bulleted,
                Some("-column") => ListKind::Column,
                _ => ListKind::Tagged,
            };
            st.lists.push(kind);
            if st.lists.len() > 1 {
                b.indent();
            }
        }
        "El" => {
            if st.lists.len() > 1 {
                b.dedent();
            }
            st.lists.pop();
            if st.lists.is_empty() {
                b.finish();
            }
        }
        "It" => {
            let top = st.lists.len() <= 1;
            match st.lists.last().copied().unwrap_or(ListKind::Tagged) {
                ListKind::Bulleted => b.tagged_at("\u{2022}", top),
                ListKind::Column => {
                    let row = render_inline(st, args);
                    b.push_line(&row);
                }
                ListKind::Tagged => {
                    if args.contains(&"Xo") {
                        let head: Vec<&str> =
                            args.iter().copied().take_while(|a| *a != "Xo").collect();
                        let mut head = render_inline(st, &head);
                        if !head.is_empty() {
                            // Spacing mode changes inside the block apply
                            // after the head was already spaced.
                            head.push(' ');
                        }
                        st.xo_tag = Some(head);
                    } else {
                        let tag = render_inline(st, args);
                        b.tagged_at(&tag, top);
                    }
                }
            }
        }
        "Xc" => {
            if let Some(tag) = st.xo_tag.take() {
                let top = st.lists.len() <= 1;
                b.tagged_at(&tag, top);
            }
        }
        "Bd" => b.set_nofill(true),
        "Ed" => b.set_nofill(false),
        "D1" | "Dl" => {
            let t = render_inline(st, args);
            b.push_line(&t);
        }
        "Rs" => st.in_ref = true,
        "Sm" => match args.first().copied() {
            Some("off") => st.sm = false,
            Some("on") => st.sm = true,
            _ => st.sm = !st.sm,
        },
        "Nm" if b.page.zones.len() == 1 && st.name.is_empty() => {
            if let Some(n) = args.first() {
                st.name = n.to_string();
            }
            let t = render_inline_with(st, "Nm", args);
            push_inline(b, st, &t);
        }
        "Nd" => {
            let t = format!("- {}", render_inline(st, args));
            push_inline(b, st, &t);
        }
        "Bf" | "Ef" | "Bk" | "Ek" | "Ex" | "Rv" | "Ud" | "Bt" | "Hf" | "Fd" | "In" => {}
        _ if is_macro(name) => {
            let t = render_inline_with(st, name, args);
            push_inline(b, st, &t);
        }
        _ => {}
    }
}

fn push_inline(b: &mut Builder, st: &mut State, t: &str) {
    if t.trim().is_empty() {
        return;
    }
    if let Some(tag) = st.xo_tag.as_mut() {
        if st.sm && !tag.is_empty() && !tag.ends_with(' ') {
            tag.push(' ');
        }
        tag.push_str(t.trim());
    } else {
        b.push_text(t);
    }
}

fn render_inline(st: &State, args: &[&str]) -> String {
    let Some((first, rest)) = args.split_first() else {
        return String::new();
    };
    if is_macro(first) {
        render_inline_with(st, first, rest)
    } else {
        render_inline_with(st, "No", args)
    }
}

struct Piece {
    text: String,
    glue_before: bool,
    glue_after: bool,
}

fn piece(text: impl Into<String>) -> Piece {
    Piece {
        text: text.into(),
        glue_before: false,
        glue_after: false,
    }
}

const CLOSING_PUNCT: &[&str] = &[".", ",", ";", ":", "?", "!", ")", "]", "}"];
const OPENING_PUNCT: &[&str] = &["(", "[", "{"];

/// Render a macro line starting with `first` followed by `args`.
fn render_inline_with(st: &State, first: &str, args: &[&str]) -> String {
    let mut toks: Vec<&str> = Vec::with_capacity(args.len() + 1);
    toks.push(first);
    toks.extend_from_slice(args);
    let mut pieces: Vec<Piece> = Vec::new();
    let mut closers: Vec<&str> = Vec::new();
    let mut sm = st.sm;
    let mut fl_active = false;
    let mut i = 0;
    let arg_at = |i: usize| -> Option<&str> {
        toks.get(i)
            .copied()
            .filter(|t| !is_macro(t) && !CLOSING_PUNCT.contains(t))
    };
    while i < toks.len() {
        let t = toks[i];
        i += 1;
        if is_macro(t) {
            fl_active = false;
        }
        match t {
            "Fl" => match toks.get(i) {
                Some(&"Fl") => {
                    let mut p = piece("-");
                    p.glue_after = true;
                    pieces.push(p);
                }
                Some(next) if !is_macro(next) && !CLOSING_PUNCT.contains(next) => {
                    fl_active = true;
                }
                _ => pieces.push(piece("-")),
            },
            "Ar" => {
                if arg_at(i).is_none() {
                    pieces.push(piece("file ..."));
                }
            }
            "Nm" => {
                if arg_at(i).is_none() {
                    pieces.push(piece(st.name.clone()));
                }
            }
            "Op" => {
                let mut p = piece("[");
                p.glue_after = true;
                pieces.push(p);
                closers.push("]");
            }
            "Oo" | "Bo" | "Bq" => {
                let mut p = piece("[");
                p.glue_after = true;
                pieces.push(p);
                if t == "Bq" {
                    closers.push("]");
                }
            }
            "Oc" | "Bc" => {
                let mut p = piece("]");
                p.glue_before = true;
                pieces.push(p);
            }
            "Po" | "Pq" => {
                let mut p = piece("(");
                p.glue_after = true;
                pieces.push(p);
                if t == "Pq" {
                    closers.push(")");
                }
            }
            "Pc" => {
                let mut p = piece(")");
                p.glue_before = true;
                pieces.push(p);
            }
            "Bro" | "Brq" => {
                let mut p = piece("{");
                p.glue_after = true;
                pieces.push(p);
                if t == "Brq" {
                    closers.push("}");
                }
            }
            "Brc" => {
                let mut p = piece("}");
                p.glue_before = true;
                pieces.push(p);
            }
            "Ao" | "Aq" => {
                let mut p = piece("<");
                p.glue_after = true;
                pieces.push(p);
                if t == "Aq" {
                    closers.push(">");
                }
            }
            "Ac" => {
                let mut p = piece(">");
                p.glue_before = true;
                pieces.push(p);
            }
            "Do" | "Dq" => {
                let mut p = piece("\"");
                p.glue_after = true;
                pieces.push(p);
                if t == "Dq" {
                    closers.push("\"");
                }
            }
            "Dc" => {
                let mut p = piece("\"");
                p.glue_before = true;
                pieces.push(p);
            }
            "So" | "Sq" | "Ql" | "Qo" | "Qq" => {
                let mut p = piece("'");
                p.glue_after = true;
                pieces.push(p);
                if t != "So" && t != "Qo" {
                    closers.push("'");
                }
            }
            "Sc" | "Qc" => {
                let mut p = piece("'");
                p.glue_before = true;
                pieces.push(p);
            }
            "Ns" => {
                if let Some(last) = pieces.last_mut() {
                    last.glue_after = true;
                }
            }
            "Ap" => {
                let mut p = piece("'");
                p.glue_before = true;
                p.glue_after = true;
                pieces.push(p);
            }
            "Pf" => {
                if let Some(a) = arg_at(i) {
                    i += 1;
                    let mut p = piece(a);
                    p.glue_after = true;
                    pieces.push(p);
                }
            }
            "Xr" => {
                let name = arg_at(i);
                let sec = arg_at(i + 1);
                match (name, sec) {
                    (Some(n), Some(s)) => {
                        i += 2;
                        pieces.push(piece(format!("{n}({s})")));
                    }
                    (Some(n), None) => {
                        i += 1;
                        pieces.push(piece(n));
                    }
                    _ => {}
                }
            }
            "Fn" => {
                if let Some(a) = arg_at(i) {
                    i += 1;
                    pieces.push(piece(format!("{a}()")));
                }
            }
            "Sm" => {
                match arg_at(i) {
                    Some("off") => sm = false,
                    Some("on") => sm = true,
                    _ => {}
                }
                i += 1;
            }
            "Ta" => pieces.push(piece("  ")),
            "Bx" => pieces.push(piece("BSD")),
            "Ux" => pieces.push(piece("UNIX")),
            "Ox" => pieces.push(piece("OpenBSD")),
            "Fx" => pieces.push(piece("FreeBSD")),
            "Nx" => pieces.push(piece("NetBSD")),
            "Dx" => pieces.push(piece("DragonFly")),
            "At" => pieces.push(piece("AT&T UNIX")),
            "Xo" | "Xc" | "No" | "Ad" | "An" | "Cd" | "Cm" | "Dv" | "Em" | "Er" | "Ev" | "Fa"
            | "Ft" | "Ic" | "Li" | "Lk" | "Ms" | "Mt" | "Pa" | "St" | "Sx" | "Sy" | "Tn" | "Va"
            | "Vt" | "Eo" | "Ec" | "En" | "Es" | "Fo" | "Fc" | "Fr" | "Lb" | "Ot" | "Bsx"
            | "It" | "D1" | "Dl" | "Nd" => {}
            _ if is_macro(t) => {}
            _ => {
                let mut p = if fl_active && !CLOSING_PUNCT.contains(&t) && t != "|" {
                    piece(format!("-{t}"))
                } else {
                    piece(t)
                };
                if CLOSING_PUNCT.contains(&t) {
                    p.glue_before = true;
                } else if OPENING_PUNCT.contains(&t) {
                    p.glue_after = true;
                }
                pieces.push(p);
            }
        }
    }
    for c in closers.into_iter().rev() {
        let mut p = piece(c);
        p.glue_before = true;
        pieces.push(p);
    }
    let mut out = String::new();
    let mut glue = true;
    for p in pieces {
        if p.text.is_empty() {
            continue;
        }
        if !glue && !p.glue_before && sm {
            out.push(' ');
        }
        out.push_str(&p.text);
        glue = p.glue_after;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st() -> State {
        State {
            name: "ssh".into(),
            lists: Vec::new(),
            xo_tag: None,
            sm: true,
            in_ref: false,
        }
    }

    fn r(args: &[&str]) -> String {
        render_inline(&st(), args)
    }

    #[test]
    fn flag_with_argument() {
        assert_eq!(r(&["Fl", "o", "Ar", "option"]), "-o option");
        assert_eq!(r(&["Fl", "4"]), "-4");
        assert_eq!(r(&["Fl", "Fl", "long"]), "--long");
        assert_eq!(r(&["Fl", "E", ",", "-preserve-env"]), "-E, --preserve-env");
        assert_eq!(r(&["Fl", "h", "|", "K"]), "-h | -K");
    }

    #[test]
    fn optional_and_nested_brackets() {
        assert_eq!(r(&["Op", "Fl", "ABkNnS"]), "[-ABkNnS]");
        assert_eq!(
            r(&["Op", "Ar", "command", "Op", "Ar", "arg", "..."]),
            "[command [arg ...]]"
        );
        assert_eq!(
            r(&["Oo", "Ar", "bind_address", ":", "Oc", "Ns", "Ar", "port"]),
            "[bind_address:]port"
        );
    }

    #[test]
    fn cross_reference_and_punctuation() {
        assert_eq!(r(&["Xr", "ssh_config", "5", "."]), "ssh_config(5).");
        assert_eq!(r(&["Nm", "."]), "ssh.");
        assert_eq!(r(&["Pq", "Ar", "x"]), "(x)");
    }
}
