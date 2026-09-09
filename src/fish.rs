//! Mine fish shell completion files for option argument policies. Man
//! pages sometimes omit an option's argument; `complete -c tool -s x -r`
//! says it takes one. Only `none -> required` upgrades are produced.

use std::path::{Path, PathBuf};

use crate::knowledge::Override;
use crate::page::ArgPolicy;

/// One `complete` invocation reduced to what the matcher needs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Rule {
    pub command: Option<String>,
    pub shorts: Vec<String>,
    pub longs: Vec<String>,
    /// `-o`/`--old-option`: single-dash long options.
    pub olds: Vec<String>,
    pub requires_parameter: bool,
}

#[derive(Debug, Clone)]
pub struct Completions {
    dirs: Vec<PathBuf>,
}

impl Completions {
    pub fn with_dirs(dirs: Vec<PathBuf>) -> Self {
        Self { dirs }
    }

    /// System and user completion directories, in fish's own search order.
    pub fn from_env() -> Self {
        let mut dirs = Vec::new();
        if let Some(home) = std::env::var_os("HOME") {
            let cfg = std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(&home).join(".config"));
            dirs.push(cfg.join("fish/completions"));
            let data = std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(&home).join(".local/share"));
            dirs.push(data.join("fish/vendor_completions.d"));
        }
        let data_dirs =
            std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
        for d in data_dirs.split(':').filter(|d| !d.is_empty()) {
            dirs.push(Path::new(d).join("fish/vendor_completions.d"));
            dirs.push(Path::new(d).join("fish/completions"));
        }
        Self { dirs }
    }

    /// Argument-policy upgrades for `command`, or empty when no completion
    /// file exists.
    pub fn overrides_for(&self, command: &str) -> Vec<Override> {
        for dir in &self.dirs {
            let path = dir.join(format!("{command}.fish"));
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            return overrides(command, &parse(&text));
        }
        Vec::new()
    }
}

pub fn overrides(command: &str, rules: &[Rule]) -> Vec<Override> {
    let mut out = Vec::new();
    for r in rules {
        if !r.requires_parameter || r.command.as_deref().is_some_and(|c| c != command) {
            continue;
        }
        let spellings = r
            .shorts
            .iter()
            .map(|s| format!("-{s}"))
            .chain(r.longs.iter().map(|l| format!("--{l}")))
            .chain(r.olds.iter().map(|o| format!("-{o}")));
        for option in spellings {
            out.push(Override {
                command: command.to_string(),
                option,
                arg_policy: ArgPolicy::Required,
            });
        }
    }
    out
}

/// Parse every `complete ...` command in a fish script.
pub fn parse(text: &str) -> Vec<Rule> {
    tokenize(text)
        .into_iter()
        .filter(|cmd| cmd.first().map(String::as_str) == Some("complete"))
        .filter_map(|cmd| rule_from(&cmd[1..]))
        .collect()
}

fn rule_from(args: &[String]) -> Option<Rule> {
    let mut rule = Rule::default();
    let mut i = 0;
    let mut positional_command = true;
    while i < args.len() {
        let a = args[i].as_str();
        i += 1;
        let take = |i: &mut usize| -> Option<String> {
            let v = args.get(*i).cloned();
            *i += 1;
            v
        };
        match a {
            "-c" | "--command" => rule.command = take(&mut i),
            "-s" | "--short-option" => rule.shorts.extend(take(&mut i)),
            "-l" | "--long-option" => rule.longs.extend(take(&mut i)),
            "-o" | "--old-option" => rule.olds.extend(take(&mut i)),
            "-r" | "--require-parameter" | "-x" | "--exclusive" => rule.requires_parameter = true,
            "-a" | "--arguments" | "-d" | "--description" | "-n" | "--condition" | "-w"
            | "--wraps" | "-p" | "--path" => {
                i += 1;
            }
            "-f" | "--no-files" | "-F" | "--force-files" | "-k" | "--keep-order" | "-e"
            | "--erase" | "-A" | "--authoritative" | "-u" | "--unauthoritative" => {}
            _ if a.starts_with('-') && a.len() > 2 && !a.starts_with("--") => {
                // Combined short flags such as `-xa LIST` or `-fa`.
                let flags: Vec<char> = a[1..].chars().collect();
                for (k, f) in flags.iter().enumerate() {
                    match f {
                        'r' | 'x' => rule.requires_parameter = true,
                        'c' | 's' | 'l' | 'o' | 'a' | 'd' | 'n' | 'w' | 'p'
                            if k == flags.len() - 1 =>
                        {
                            let v = take(&mut i);
                            match f {
                                'c' => rule.command = v,
                                's' => rule.shorts.extend(v),
                                'l' => rule.longs.extend(v),
                                'o' => rule.olds.extend(v),
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ if positional_command && !a.starts_with('-') && rule.command.is_none() => {
                rule.command = Some(a.to_string());
            }
            _ => {}
        }
        positional_command = false;
    }
    if rule.shorts.is_empty() && rule.longs.is_empty() && rule.olds.is_empty() {
        return None;
    }
    Some(rule)
}

/// Split a fish script into commands (token lists). Handles single and
/// double quotes, backslash escapes, `\`-newline continuation, `;`, and
/// comments. Command substitutions inside quotes stay opaque text.
fn tokenize(text: &str) -> Vec<Vec<String>> {
    let mut commands = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut tok = String::new();
    let mut in_tok = false;
    let mut chars = text.chars().peekable();
    let flush_tok = |tok: &mut String, in_tok: &mut bool, current: &mut Vec<String>| {
        if *in_tok {
            current.push(std::mem::take(tok));
            *in_tok = false;
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_tok = true;
                for q in chars.by_ref() {
                    if q == '\'' {
                        break;
                    }
                    tok.push(q);
                }
            }
            '"' => {
                in_tok = true;
                while let Some(q) = chars.next() {
                    match q {
                        '"' => break,
                        '\\' => {
                            if let Some(n) = chars.next() {
                                if !matches!(n, '"' | '\\' | '$' | '\n') {
                                    tok.push('\\');
                                }
                                if n != '\n' {
                                    tok.push(n);
                                }
                            }
                        }
                        _ => tok.push(q),
                    }
                }
            }
            '\\' => match chars.next() {
                Some('\n') | None => {}
                Some(n) => {
                    in_tok = true;
                    tok.push(n);
                }
            },
            '#' if !in_tok => {
                for q in chars.by_ref() {
                    if q == '\n' {
                        break;
                    }
                }
                flush_tok(&mut tok, &mut in_tok, &mut current);
                if !current.is_empty() {
                    commands.push(std::mem::take(&mut current));
                }
            }
            '\n' | ';' => {
                flush_tok(&mut tok, &mut in_tok, &mut current);
                if !current.is_empty() {
                    commands.push(std::mem::take(&mut current));
                }
            }
            c if c.is_whitespace() => flush_tok(&mut tok, &mut in_tok, &mut current),
            c => {
                in_tok = true;
                tok.push(c);
            }
        }
    }
    flush_tok(&mut tok, &mut in_tok, &mut current);
    if !current.is_empty() {
        commands.push(current);
    }
    commands
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_and_long_with_required_parameter() {
        let rules = parse("complete -c grep -s A -l after-context -d \"Print NUM lines\" -x\n");
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].command.as_deref(), Some("grep"));
        assert_eq!(rules[0].shorts, ["A"]);
        assert_eq!(rules[0].longs, ["after-context"]);
        assert!(rules[0].requires_parameter);
    }

    #[test]
    fn combined_flags_and_positional_command() {
        let rules = parse(
            "complete git -x -n __fish_git_needs_command -s C -a '(__fish_complete_directories)' -d 'run as if'\ncomplete -c rsync -l stderr -xa 'errors all client' -d \"mode\"\n",
        );
        assert_eq!(rules[0].command.as_deref(), Some("git"));
        assert_eq!(rules[0].shorts, ["C"]);
        assert!(rules[0].requires_parameter);
        assert_eq!(rules[1].longs, ["stderr"]);
        assert!(rules[1].requires_parameter, "-xa implies --exclusive");
    }

    #[test]
    fn multiline_quoted_argument_does_not_split_commands() {
        let text = "complete -c rsync -l info -d \"Fine\" -xa \"\nFLAGS\nHELP\n\"\ncomplete -c rsync -s q -l quiet -d \"Quiet\"\n";
        let rules = parse(text);
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[1].shorts, ["q"]);
        assert!(!rules[1].requires_parameter);
    }

    #[test]
    fn overrides_only_for_parameter_taking_options_of_that_command() {
        let rules = parse("complete -c t -s a -r\ncomplete -c t -s b\ncomplete -c other -s c -r\n");
        let o = overrides("t", &rules);
        let names: Vec<&str> = o.iter().map(|o| o.option.as_str()).collect();
        assert_eq!(names, ["-a"]);
        assert!(o.iter().all(|o| o.arg_policy == ArgPolicy::Required));
    }
}

#[cfg(test)]
mod dir_tests {
    use super::*;

    #[test]
    fn fixture_completions_yield_required_overrides() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fish/completions");
        let c = Completions::with_dirs(vec![dir]);
        let o = c.overrides_for("ambig");
        let names: Vec<&str> = o.iter().map(|o| o.option.as_str()).collect();
        assert_eq!(names, ["-n", "--count"]);
        assert!(c.overrides_for("nothing-here").is_empty());
    }
}
