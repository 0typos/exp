//! Rendering of roff escape sequences into plain text.
//!
//! This is not a troff interpreter. It maps the escapes that occur in
//! real-world man pages to their visible text and drops the rest (fonts,
//! sizes, motions, device controls).

use std::collections::HashMap;

/// Strings defined with `.ds` plus the defaults every page relies on.
#[derive(Debug, Clone)]
pub struct Strings(HashMap<String, String>);

impl Default for Strings {
    fn default() -> Self {
        let mut map = HashMap::new();
        for (k, v) in [
            ("Aq", "'"),
            ("lq", "\""),
            ("rq", "\""),
            ("R", "(R)"),
            ("Tm", "(TM)"),
            ("L", "L"),
            ("O", "O"),
        ] {
            map.insert(k.to_string(), v.to_string());
        }
        Self(map)
    }
}

impl Strings {
    pub fn define(&mut self, name: &str, value: &str) {
        self.0.insert(name.to_string(), value.to_string());
    }

    fn get(&self, name: &str) -> &str {
        self.0.get(name).map(String::as_str).unwrap_or("")
    }
}

fn glyph(name: &str) -> Option<&'static str> {
    Some(match name {
        "em" => "\u{2014}",
        "en" => "\u{2013}",
        "hy" => "-",
        "bu" => "\u{2022}",
        "co" => "\u{a9}",
        "rg" => "\u{ae}",
        "tm" => "\u{2122}",
        "dq" => "\"",
        "aq" => "'",
        "cq" | "oq" => "'",
        "lq" | "rq" => "\"",
        "Fo" => "\u{ab}",
        "Fc" => "\u{bb}",
        "->" => "\u{2192}",
        "<-" => "\u{2190}",
        "<=" => "\u{2264}",
        ">=" => "\u{2265}",
        "==" => "\u{2261}",
        "!=" => "\u{2260}",
        "+-" => "\u{b1}",
        "mu" => "\u{d7}",
        "di" => "\u{f7}",
        "de" => "\u{b0}",
        "ct" => "\u{a2}",
        "sc" => "\u{a7}",
        "ps" => "\u{b6}",
        "dg" => "\u{2020}",
        "dd" => "\u{2021}",
        "ha" => "^",
        "ti" => "~",
        "sl" => "/",
        "rs" => "\\",
        "at" => "@",
        "sh" => "#",
        "Do" => "$",
        "ga" => "`",
        "ru" | "ul" => "_",
        "br" | "ba" | "bv" => "|",
        "lB" => "[",
        "rB" => "]",
        "lC" => "{",
        "rC" => "}",
        "la" => "<",
        "ra" => ">",
        "pl" => "+",
        "mi" => "-",
        "eq" => "=",
        "**" => "*",
        "ss" => "\u{df}",
        "12" => "\u{bd}",
        "14" => "\u{bc}",
        "34" => "\u{be}",
        "%" => "",
        "ci" => "\u{25cb}",
        "sq" => "\u{25a1}",
        "OK" => "\u{2713}",
        "u" => "\u{b5}",
        _ => return None,
    })
}

fn named_glyph(name: &str) -> String {
    if let Some(g) = glyph(name) {
        return g.to_string();
    }
    if let Some(hex) = name.strip_prefix('u') {
        if let Some(c) = u32::from_str_radix(hex, 16).ok().and_then(char::from_u32) {
            return c.to_string();
        }
    }
    if let Some(dec) = name.strip_prefix("char") {
        if let Some(c) = dec.parse::<u32>().ok().and_then(char::from_u32) {
            return c.to_string();
        }
    }
    String::new()
}

/// Render escapes in one logical line (continuations already joined).
/// Returns the visible text. A `\"` or `\#` comment terminates the text.
pub fn render(input: &str, strings: &Strings) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c != '\\' {
            out.push(c);
            i += 1;
            continue;
        }
        i += 1;
        let Some(&e) = chars.get(i) else {
            break;
        };
        i += 1;
        match e {
            '\\' => out.push('\\'),
            '-' => out.push('-'),
            'e' => out.push('\\'),
            '&' | '^' | '|' | '%' | ':' | ',' | '/' | 'd' | 'u' | 'r' | 'p' | 'a' | 'E' | 'c'
            | '{' | '}' => {}
            '~' | ' ' | '0' | 't' => out.push(' '),
            '.' => out.push('.'),
            '\'' => out.push('\''),
            '`' => out.push('`'),
            '"' | '#' => break,
            'f' => {
                i = skip_font_or_size(&chars, i);
            }
            's' => {
                // \s+N, \s-N, \sN, \s(NN, \s[..]
                if matches!(chars.get(i), Some('+') | Some('-')) {
                    i += 1;
                }
                i = skip_font_or_size(&chars, i);
            }
            '(' => {
                let name: String = chars.iter().skip(i).take(2).collect();
                i += name.chars().count();
                out.push_str(&named_glyph(&name));
            }
            '[' => {
                let (name, next) = take_until(&chars, i, ']');
                i = next;
                out.push_str(&named_glyph(&name));
            }
            '*' => {
                let (name, next) = take_name(&chars, i);
                i = next;
                out.push_str(strings.get(&name));
            }
            'X' | 'h' | 'v' | 'w' | 'l' | 'L' | 'N' | 'o' | 'b' | 'D' | 'H' | 'S' | 'R' | 'Y'
            | 'A' | 'B' | 'V' | 'k' | 'M' | 'm' | 'C' | 'O' => {
                if chars.get(i) == Some(&'\'') {
                    let (body, next) = take_until(&chars, i + 1, '\'');
                    i = next;
                    if e == 'o' {
                        // overstrike: keep the first glyph
                        if let Some(ch) = body.chars().next() {
                            out.push(ch);
                        }
                    }
                } else if e == 'm' || e == 'M' || e == 'C' || e == 'O' {
                    i = skip_font_or_size(&chars, i);
                }
            }
            'z' => {
                // zero-width: skip the following glyph
                if chars.get(i) == Some(&'\\') {
                    // render the next escape into a scratch buffer and drop it
                    let rest: String = chars[i..].iter().collect();
                    let consumed = escape_len(&rest);
                    i += consumed;
                } else {
                    i += 1;
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// Number of chars the escape at the start of `s` occupies (including `\`).
fn escape_len(s: &str) -> usize {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() < 2 {
        return chars.len();
    }
    match chars[1] {
        'f' | 's' => skip_font_or_size(&chars, 2),
        '(' => 4.min(chars.len()),
        '[' => take_until(&chars, 2, ']').1,
        '*' => take_name(&chars, 2).1,
        _ => 2,
    }
}

fn skip_font_or_size(chars: &[char], i: usize) -> usize {
    match chars.get(i) {
        Some('(') => (i + 3).min(chars.len()),
        Some('[') => take_until(chars, i + 1, ']').1,
        Some(_) => i + 1,
        None => i,
    }
}

fn take_until(chars: &[char], start: usize, end: char) -> (String, usize) {
    let mut s = String::new();
    let mut i = start;
    while i < chars.len() && chars[i] != end {
        s.push(chars[i]);
        i += 1;
    }
    (s, (i + 1).min(chars.len()))
}

/// Name after `\*`, `\n` etc: `X`, `(XX`, or `[name]`.
fn take_name(chars: &[char], i: usize) -> (String, usize) {
    match chars.get(i) {
        Some('(') => {
            let name: String = chars.iter().skip(i + 1).take(2).collect();
            (name.clone(), i + 1 + name.chars().count())
        }
        Some('[') => take_until(chars, i + 1, ']'),
        Some(c) => (c.to_string(), i + 1),
        None => (String::new(), i),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(s: &str) -> String {
        render(s, &Strings::default())
    }

    #[test]
    fn fonts_and_dashes_render_to_plain_text() {
        assert_eq!(r("\\fB\\-x\\fR, \\fB\\-\\-extract\\fP"), "-x, --extract");
        assert_eq!(r("\\f[B]bold\\f[R] \\fIit\\fP"), "bold it");
        assert_eq!(r("\\f(CWmono\\fP"), "mono");
    }

    #[test]
    fn hyphenation_and_zero_width_escapes_vanish() {
        assert_eq!(r("\\-\\^\\-help"), "--help");
        assert_eq!(r("foo\\&bar\\%baz"), "foobarbaz");
        assert_eq!(r("emacs\\/ mode\\,"), "emacs mode");
    }

    #[test]
    fn device_control_and_link_escapes_are_dropped() {
        let s = "\\X'tty: link https://example'\\fB\\-a\\fP\\X'tty: link'";
        assert_eq!(r(s), "-a");
        assert_eq!(r("a\\h'2n'b\\s+2big\\s0"), "abbig");
    }

    #[test]
    fn glyphs_and_strings_map_to_characters() {
        assert_eq!(
            r("\\(aqx\\(aq \\(bu \\[u2014] \\*(Aq \\*[Aq]"),
            "'x' \u{2022} \u{2014} ' '"
        );
        assert_eq!(r("\\(em"), "\u{2014}");
        let mut st = Strings::default();
        st.define("Nm", "prog");
        assert_eq!(render("\\*(Nm", &st), "prog");
    }

    #[test]
    fn inline_comment_terminates_text() {
        assert_eq!(r("visible \\\" hidden"), "visible ");
        assert_eq!(r("a\\\\b"), "a\\b");
    }
}
