//! Parse a rendered option tag (`-n, --lines=[-]NUM`, `-exec command ;`,
//! `bs=BYTES`, `-o option`) into an [`OptSpec`].

use crate::page::{ArgPolicy, OptSpec};

/// Returns None when the tag does not start with an option spelling.
pub fn parse_tag(tag: &str) -> Option<OptSpec> {
    let mut spec = OptSpec {
        shorts: Vec::new(),
        longs: Vec::new(),
        arg_policy: ArgPolicy::None,
        arg_name: None,
    };
    let mut expect_arg = false;
    let mut seen_option = false;
    for raw in tag.split_whitespace().flat_map(split_alternatives) {
        let tok = raw.trim_end_matches(',');
        if tok.is_empty() || tok == "or" || tok == "/" || tok == "|" {
            continue;
        }
        if let Some((name, rest)) = split_option(tok) {
            seen_option = true;
            expect_arg = false;
            let bucket = if name.len() == 2 && name.starts_with('-') && !name.starts_with("--") {
                &mut spec.shorts
            } else {
                &mut spec.longs
            };
            if !bucket.iter().any(|s| s == name) {
                bucket.push(name.to_string());
            }
            match rest {
                Some(r) if r.starts_with("[=") => {
                    let inner = r.trim_start_matches("[=").trim_end_matches(']');
                    set_arg(&mut spec, ArgPolicy::Optional, inner);
                }
                Some(r) if r.starts_with('=') => {
                    let inner = &r[1..];
                    if inner.is_empty() {
                        expect_arg = true;
                    } else {
                        set_arg(&mut spec, ArgPolicy::Required, inner);
                    }
                }
                Some(r) if r.starts_with('[') => {
                    let inner = r.trim_start_matches('[').trim_end_matches(']');
                    set_arg(&mut spec, ArgPolicy::Optional, inner);
                }
                _ => expect_arg = true,
            }
            continue;
        }
        if !seen_option {
            return None;
        }
        if expect_arg {
            expect_arg = false;
            if tok == ";" || tok == "+" || tok == "{}" || tok == "..." {
                continue;
            }
            let (policy, name) = if tok.starts_with('[') && tok.ends_with(']') {
                (
                    ArgPolicy::Optional,
                    tok.trim_matches(|c| c == '[' || c == ']'),
                )
            } else {
                (ArgPolicy::Required, tok)
            };
            set_arg(&mut spec, policy, name);
        }
    }
    if !seen_option {
        return None;
    }
    Some(spec)
}

/// `-v|--volume[=X]` is two spellings; `true|false` is one argument.
/// Split at a `|` only when an option spelling follows it.
fn split_alternatives(tok: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    for (i, _) in tok.match_indices('|') {
        if tok[i + 1..].starts_with('-') {
            parts.push(&tok[start..i]);
            start = i + 1;
        }
    }
    parts.push(&tok[start..]);
    parts
}

fn set_arg(spec: &mut OptSpec, policy: ArgPolicy, name: &str) {
    let name = name.trim_end_matches("...").trim_end_matches(',');
    // docker style `--rm=true|false`: a boolean flag. `--rm=false` still
    // matches through the `=` split, and `-it` keeps `t` as an option.
    if name.eq_ignore_ascii_case("true|false") {
        return;
    }
    if policy == ArgPolicy::Required || spec.arg_policy == ArgPolicy::None {
        spec.arg_policy = policy;
    }
    if spec.arg_name.is_none() && !name.is_empty() {
        spec.arg_name = Some(name.to_string());
    }
}

/// Split `--lines=[-]NUM` into (`--lines`, Some(`=[-]NUM`)). Returns None
/// for tokens that are not option spellings.
fn split_option(tok: &str) -> Option<(&str, Option<&str>)> {
    let is_dash = tok.starts_with('-') && tok.len() >= 2;
    let is_plus =
        tok.starts_with('+') && tok.len() >= 2 && tok.as_bytes()[1].is_ascii_alphanumeric();
    if is_dash || is_plus {
        if tok == "--" || tok == "-" {
            return Some((tok, None));
        }
        let body = &tok[1..];
        let body = body.strip_prefix('-').unwrap_or(body);
        // Option names: alnum, `-`, `_`, `.`, `?`, `#`, `@`.
        let name_len = body
            .find(|c: char| !(c.is_ascii_alphanumeric() || "-_.?#@".contains(c)))
            .unwrap_or(body.len());
        if name_len == 0 {
            return None;
        }
        let prefix_len = tok.len() - body.len();
        let name = &tok[..prefix_len + name_len];
        let rest = &tok[prefix_len + name_len..];
        let name = name.trim_end_matches(['.', ':']);
        return Some((name, (!rest.is_empty()).then_some(rest)));
    }
    // dd-style `bs=BYTES`
    let eq = tok.find('=')?;
    let key = &tok[..eq];
    if key.is_empty()
        || !key.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    // The caller treats a bare `=` like a missing value.
    Some((&tok[..=eq], Some(&tok[eq..])))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(tag: &str) -> OptSpec {
        parse_tag(tag).unwrap_or_else(|| panic!("{tag:?} should parse as an option"))
    }

    #[test]
    fn gnu_short_long_with_required_arg() {
        let s = p("-n, --lines=[-]NUM");
        assert_eq!(s.shorts, ["-n"]);
        assert_eq!(s.longs, ["--lines"]);
        assert_eq!(s.arg_policy, ArgPolicy::Required);
        assert_eq!(s.arg_name.as_deref(), Some("[-]NUM"));
    }

    #[test]
    fn optional_argument_in_brackets() {
        let s = p("--color[=WHEN]");
        assert_eq!(s.arg_policy, ArgPolicy::Optional);
        assert_eq!(s.arg_name.as_deref(), Some("WHEN"));
        let s = p("-d, --differences[=permanent]");
        assert_eq!(s.arg_policy, ArgPolicy::Optional);
    }

    #[test]
    fn separate_word_argument_is_required() {
        let s = p("-f FILE");
        assert_eq!(s.arg_policy, ArgPolicy::Required);
        assert_eq!(s.arg_name.as_deref(), Some("FILE"));
        let s = p("-o option");
        assert_eq!(s.arg_name.as_deref(), Some("option"));
        let s = p("-m <msg>");
        assert_eq!(s.arg_name.as_deref(), Some("<msg>"));
    }

    #[test]
    fn bracketed_partial_arg_is_required() {
        let s = p("-D [bind_address:]port");
        assert_eq!(s.arg_policy, ArgPolicy::Required);
        assert_eq!(s.arg_name.as_deref(), Some("[bind_address:]port"));
    }

    #[test]
    fn single_dash_long_and_trailing_terminator() {
        let s = p("-exec command ;");
        assert_eq!(s.longs, ["-exec"]);
        assert_eq!(s.arg_policy, ArgPolicy::Required);
        let s = p("-name pattern");
        assert_eq!(s.longs, ["-name"]);
    }

    #[test]
    fn key_value_grammar() {
        let s = p("bs=BYTES");
        assert_eq!(s.longs, ["bs="]);
        assert_eq!(s.arg_policy, ArgPolicy::Required);
        assert_eq!(s.arg_name.as_deref(), Some("BYTES"));
    }

    #[test]
    fn multiple_spellings_and_no_arg() {
        let s = p("-A, --catenate, --concatenate");
        assert_eq!(s.shorts, ["-A"]);
        assert_eq!(s.longs, ["--catenate", "--concatenate"]);
        assert_eq!(s.arg_policy, ArgPolicy::None);
        let s = p("-V, --version");
        assert_eq!(s.arg_policy, ArgPolicy::None);
    }

    #[test]
    fn bare_words_are_not_options() {
        assert!(parse_tag("start PATTERN...").is_none());
        assert!(parse_tag("never").is_none());
        assert!(parse_tag("").is_none());
        assert!(parse_tag("-").is_none());
    }

    #[test]
    fn repeated_spellings_are_deduplicated() {
        let s = p("-L [bind_address:]port:host:hostport, -L local_socket:host:hostport");
        assert_eq!(s.shorts, ["-L"]);
        assert_eq!(s.arg_policy, ArgPolicy::Required);
    }

    #[test]
    fn pipe_separated_spellings_and_boolean_arguments() {
        let s = p("-v|--volume[=[[HOST-DIR:]CONTAINER-DIR[:OPTIONS]]]");
        assert_eq!(s.shorts, ["-v"]);
        assert_eq!(s.longs, ["--volume"]);
        assert_eq!(s.arg_policy, ArgPolicy::Optional);
        let s = p("-t, --tty=true|false");
        assert_eq!(
            s.arg_policy,
            ArgPolicy::None,
            "boolean flags consume nothing"
        );
        let s = p("-h | -K");
        assert_eq!(s.shorts, ["-h", "-K"]);
    }

    #[test]
    fn bracketed_suffix_and_standalone_bracket_are_optional_arguments() {
        let s = p("--opt[FILE]");
        assert_eq!(
            (s.arg_policy, s.arg_name.as_deref()),
            (ArgPolicy::Optional, Some("FILE"))
        );
        let s = p("-o [FILE]");
        assert_eq!(
            (s.arg_policy, s.arg_name.as_deref()),
            (ArgPolicy::Optional, Some("FILE"))
        );
        let s = p("--color[=]");
        assert_eq!(
            (s.arg_policy, s.arg_name),
            (ArgPolicy::Optional, None),
            "an empty name is not an argument name"
        );
        let s = p("--width:COLS");
        assert_eq!(
            (s.arg_policy, s.arg_name),
            (ArgPolicy::None, None),
            "an unknown suffix is ignored"
        );
        let s = p("--file=");
        assert_eq!(
            s.arg_policy,
            ArgPolicy::None,
            "a bare `=` names no argument"
        );
    }

    #[test]
    fn required_beats_optional_and_the_first_name_sticks() {
        let s = p("-o [FILE], --out=PATH");
        assert_eq!(s.arg_policy, ArgPolicy::Required);
        assert_eq!(
            s.arg_name.as_deref(),
            Some("FILE"),
            "the first name wins even when a later spelling upgrades the policy"
        );
        let s = p("--out=PATH, -o [FILE]");
        assert_eq!(
            s.arg_policy,
            ArgPolicy::Required,
            "optional never downgrades required"
        );
    }

    #[test]
    fn find_style_terminators_are_not_argument_names() {
        let s = p("-exec command {} +");
        assert_eq!(s.arg_name.as_deref(), Some("command"));
        let s = p("-newer file ...");
        assert_eq!(s.arg_name.as_deref(), Some("file"));
        let s = p("-h | -K");
        assert_eq!(
            (s.shorts.clone(), s.arg_policy),
            (vec!["-h".to_string(), "-K".to_string()], ArgPolicy::None)
        );
        let s = p("-a|-b|-c");
        assert_eq!(s.shorts, ["-a", "-b", "-c"]);
    }

    #[test]
    fn word_separators_between_spellings_are_skipped() {
        for tag in ["-a or -b", "-a / -b", "-a | -b", "-a, -b"] {
            let s = p(tag);
            assert_eq!(
                (s.shorts.clone(), s.arg_policy),
                (vec!["-a".to_string(), "-b".to_string()], ArgPolicy::None),
                "{tag}"
            );
        }
    }

    #[test]
    fn each_find_terminator_alone_is_not_an_argument() {
        for tag in ["-exec ;", "-exec +", "-exec {}", "-name ..."] {
            let s = p(tag);
            assert_eq!(
                (s.arg_policy, s.arg_name.clone()),
                (ArgPolicy::None, None),
                "{tag}"
            );
        }
    }

    #[test]
    fn key_value_keys_must_be_identifiers() {
        assert!(parse_tag("1bs=BYTES").is_none(), "keys start with a letter");
        assert!(
            parse_tag("b$s=BYTES").is_none(),
            "keys are alphanumeric, `_`, or `-`"
        );
        assert!(parse_tag("=BYTES").is_none(), "keys are not empty");
        let s = p("if=");
        assert_eq!(
            (s.longs.clone(), s.arg_policy),
            (vec!["if=".to_string()], ArgPolicy::None)
        );
        let s = p("conv-x_1=CONVS");
        assert_eq!(s.longs, ["conv-x_1="]);
    }

    #[test]
    fn double_dash_alone_is_an_option() {
        assert_eq!(p("--").longs, ["--"]);
    }
}
