//! Declarative special cases: wrapper commands, subcommand routing,
//! non-getopt grammars, arity overrides, and shell construct text.
//! Shipped TOML is embedded; user files under `$XDG_CONFIG_HOME/exp/`
//! override per command.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::Deserialize;
use thiserror::Error;

use crate::page::{ArgPolicy, ZoneKind};

const COMMANDS_TOML: &str = include_str!("../knowledge/commands.toml");
const SHELL_TOML: &str = include_str!("../knowledge/shell.toml");
const CATEGORIES_TOML: &str = include_str!("../knowledge/categories.toml");

#[derive(Debug, Error)]
pub enum KnowledgeError {
    #[error("invalid knowledge file {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("invalid regex in operand pattern {pattern:?}: {source}")]
    Regex {
        pattern: String,
        #[source]
        source: regex::Error,
    },
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandRules {
    /// The first operand starts a new command that gets its own match.
    #[serde(default)]
    pub wraps: bool,
    /// `VAR=val` operands before the wrapped command are skipped (env).
    #[serde(default)]
    pub skip_assignments: bool,
    /// Operands consumed by the wrapper itself before the command (timeout DURATION).
    #[serde(default)]
    pub operands_before_command: usize,
    /// Options whose following arguments form a command (find -exec).
    #[serde(default)]
    pub exec_options: Vec<String>,
    /// Words that terminate such a command (`;`, `+`).
    #[serde(default)]
    pub exec_terminators: Vec<String>,
    /// Page name template for the first operand: `git-{sub}`.
    #[serde(default)]
    pub subcommand_page: Option<String>,
    /// Zone kind whose bare-word tags document subcommands (systemctl).
    #[serde(default)]
    pub subcommand_zone: Option<String>,
    /// First dashless operand is a bundle of short options (legacy tar).
    #[serde(default)]
    pub legacy_bundle: bool,
    /// Dashless operands are groups of bare single-letter tags (BSD ps).
    #[serde(default)]
    pub bare_shorts: bool,
    #[serde(default)]
    pub operand_patterns: Vec<OperandPattern>,
    /// Options whose argument is a list of `Key[=value]` items documented
    /// as tagged paragraphs in another page (`ssh -o`, `mount -o`, `git -c`).
    #[serde(default)]
    pub arg_lookups: Vec<ArgLookup>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArgLookup {
    /// Any documented spelling of the option.
    pub option: String,
    /// Page whose tags name the keys.
    pub page: String,
    /// Item separator inside the argument; `,` by default.
    #[serde(default = "default_separator")]
    pub separator: String,
}

fn default_separator() -> String {
    ",".to_string()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperandPattern {
    pub regex: String,
    pub zone: String,
    /// Substring that identifies the explaining paragraph.
    pub contains: String,
    pub label: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Override {
    pub command: String,
    pub option: String,
    pub arg_policy: ArgPolicy,
}

/// Where shell builtins are documented when they have no page of their own.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Builtins {
    pub page: String,
    pub zone: String,
}

impl Builtins {
    pub fn zone_kind(&self) -> ZoneKind {
        ZoneKind::parse(&self.zone).unwrap_or(ZoneKind::Commands)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommandsFile {
    #[serde(default)]
    commands: HashMap<String, CommandRules>,
    #[serde(default)]
    overrides: Vec<Override>,
    #[serde(default)]
    builtins: Option<Builtins>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ShellFile {
    #[serde(default)]
    constructs: HashMap<String, String>,
    #[serde(default)]
    keywords: HashMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CategoriesFile {
    #[serde(default)]
    categories: std::collections::BTreeMap<String, Vec<String>>,
}

#[derive(Debug)]
pub struct Knowledge {
    categories: std::collections::BTreeMap<String, Vec<String>>,
    commands: HashMap<String, CommandRules>,
    overrides: Vec<Override>,
    builtins: Option<Builtins>,
    constructs: HashMap<String, String>,
    keywords: HashMap<String, String>,
    patterns: HashMap<String, Vec<regex::Regex>>,
}

impl Knowledge {
    /// Shipped knowledge only.
    pub fn builtin() -> Result<Self, KnowledgeError> {
        let commands: CommandsFile = parse(COMMANDS_TOML, "<builtin>/commands.toml")?;
        let shell: ShellFile = parse(SHELL_TOML, "<builtin>/shell.toml")?;
        let categories: CategoriesFile = parse(CATEGORIES_TOML, "<builtin>/categories.toml")?;
        Self::build(commands, shell, categories)
    }

    /// Shipped knowledge with user overrides from `$XDG_CONFIG_HOME/exp/`.
    pub fn load() -> Result<Self, KnowledgeError> {
        let mut commands: CommandsFile = parse(COMMANDS_TOML, "<builtin>/commands.toml")?;
        let mut shell: ShellFile = parse(SHELL_TOML, "<builtin>/shell.toml")?;
        let dir = config_dir();
        let user_commands = dir.join("commands.toml");
        if let Ok(text) = std::fs::read_to_string(&user_commands) {
            let user: CommandsFile = parse(&text, &user_commands.display().to_string())?;
            commands.commands.extend(user.commands);
            commands.overrides.extend(user.overrides);
            if user.builtins.is_some() {
                commands.builtins = user.builtins;
            }
        }
        let user_shell = dir.join("shell.toml");
        if let Ok(text) = std::fs::read_to_string(&user_shell) {
            let user: ShellFile = parse(&text, &user_shell.display().to_string())?;
            shell.constructs.extend(user.constructs);
            shell.keywords.extend(user.keywords);
        }
        let mut categories: CategoriesFile = parse(CATEGORIES_TOML, "<builtin>/categories.toml")?;
        let user_categories = dir.join("categories.toml");
        if let Ok(text) = std::fs::read_to_string(&user_categories) {
            let user: CategoriesFile = parse(&text, &user_categories.display().to_string())?;
            categories.categories.extend(user.categories);
        }
        Self::build(commands, shell, categories)
    }

    fn build(
        commands: CommandsFile,
        shell: ShellFile,
        categories: CategoriesFile,
    ) -> Result<Self, KnowledgeError> {
        let mut patterns = HashMap::new();
        for (name, rules) in &commands.commands {
            let compiled = rules
                .operand_patterns
                .iter()
                .map(|p| {
                    regex::Regex::new(&p.regex).map_err(|source| KnowledgeError::Regex {
                        pattern: p.regex.clone(),
                        source,
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            patterns.insert(name.clone(), compiled);
        }
        Ok(Self {
            categories: categories.categories,
            commands: commands.commands,
            overrides: commands.overrides,
            builtins: commands.builtins,
            constructs: shell.constructs,
            keywords: shell.keywords,
            patterns,
        })
    }

    /// Parse knowledge from TOML text (tests and tooling).
    pub fn from_toml(commands: &str, shell: &str) -> Result<Self, KnowledgeError> {
        let commands: CommandsFile = parse(commands, "<inline>/commands.toml")?;
        let shell: ShellFile = parse(shell, "<inline>/shell.toml")?;
        Self::build(commands, shell, CategoriesFile::default())
    }

    /// Category names with their members, alphabetical.
    pub fn categories(&self) -> impl Iterator<Item = (&str, &[String])> {
        self.categories
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_slice()))
    }

    /// Members of a category (`git-*` patterns included verbatim).
    pub fn category(&self, name: &str) -> Option<&[String]> {
        self.categories.get(name).map(Vec::as_slice)
    }

    pub fn builtins(&self) -> Option<&Builtins> {
        self.builtins.as_ref()
    }

    pub fn rules(&self, command: &str) -> Option<&CommandRules> {
        self.commands.get(command)
    }

    /// Compiled operand patterns for a command, parallel to `rules().operand_patterns`.
    pub fn operand_regexes(&self, command: &str) -> &[regex::Regex] {
        self.patterns.get(command).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn overrides_for(&self, command: &str) -> impl Iterator<Item = &Override> {
        self.overrides.iter().filter(move |o| o.command == command)
    }

    pub fn construct_text(&self, key: &str) -> Option<&str> {
        self.constructs.get(key).map(String::as_str)
    }

    pub fn keyword_text(&self, key: &str) -> Option<&str> {
        self.keywords.get(key).map(String::as_str)
    }
}

impl CommandRules {
    pub fn subcommand_zone_kind(&self) -> Option<ZoneKind> {
        self.subcommand_zone.as_deref().and_then(ZoneKind::parse)
    }
}

fn parse<T: serde::de::DeserializeOwned>(text: &str, path: &str) -> Result<T, KnowledgeError> {
    toml::from_str(text).map_err(|source| KnowledgeError::Parse {
        path: PathBuf::from(path),
        source,
    })
}

pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("exp")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_knowledge_parses_and_has_expected_entries() {
        let k = Knowledge::builtin().expect("builtin knowledge is valid");
        assert!(k.rules("sudo").is_some_and(|r| r.wraps));
        assert_eq!(
            k.rules("git").and_then(|r| r.subcommand_page.as_deref()),
            Some("git-{sub}")
        );
        assert_eq!(
            k.rules("systemctl").and_then(|r| r.subcommand_zone_kind()),
            Some(ZoneKind::Commands)
        );
        assert!(k.construct_text("pipe").is_some());
        assert!(k.keyword_text("for").is_some());
        assert!(!k.operand_regexes("chmod").is_empty());
        assert_eq!(k.builtins().map(|b| b.page.as_str()), Some("bash"));
        assert!(
            k.category("network")
                .is_some_and(|m| m.iter().any(|t| t == "ssh"))
        );
        assert!(
            k.category("git")
                .is_some_and(|m| m.iter().any(|t| t == "git-*"))
        );
    }
}
