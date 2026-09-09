//! The extracted page model: zones (man page sections), paragraphs, and
//! the option specification attached to option paragraphs.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page {
    pub name: String,
    pub section: String,
    pub zones: Vec<Zone>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ZoneKind {
    Name,
    Synopsis,
    Description,
    Options,
    Commands,
    Examples,
    Environment,
    Files,
    ExitStatus,
    SeeAlso,
    Other,
}

impl ZoneKind {
    /// Canonical kind for a raw section title such as `COMMAND-LINE OPTIONS`.
    pub fn from_title(title: &str) -> Self {
        let t = title.trim().to_ascii_uppercase();
        if t == "NAME" {
            Self::Name
        } else if t == "SYNOPSIS" || t == "USAGE" {
            Self::Synopsis
        } else if t.contains("OPTION") || t == "FLAGS" || t == "SWITCHES" {
            Self::Options
        } else if t == "DESCRIPTION" {
            Self::Description
        } else if t.contains("COMMAND") && !t.contains("LINE") {
            Self::Commands
        } else if t.starts_with("EXAMPLE") {
            Self::Examples
        } else if t.starts_with("ENVIRONMENT") {
            Self::Environment
        } else if t == "FILES" {
            Self::Files
        } else if t == "EXIT STATUS" || t == "RETURN VALUE" || t == "DIAGNOSTICS" {
            Self::ExitStatus
        } else if t == "SEE ALSO" {
            Self::SeeAlso
        } else {
            Self::Other
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Synopsis => "synopsis",
            Self::Description => "description",
            Self::Options => "options",
            Self::Commands => "commands",
            Self::Examples => "examples",
            Self::Environment => "environment",
            Self::Files => "files",
            Self::ExitStatus => "exit_status",
            Self::SeeAlso => "see_also",
            Self::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "name" => Self::Name,
            "synopsis" => Self::Synopsis,
            "description" => Self::Description,
            "options" => Self::Options,
            "commands" => Self::Commands,
            "examples" => Self::Examples,
            "environment" => Self::Environment,
            "files" => Self::Files,
            "exit_status" => Self::ExitStatus,
            "see_also" => Self::SeeAlso,
            "other" => Self::Other,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Zone {
    pub kind: ZoneKind,
    /// Raw title; subsections are `PARENT / SUB`.
    pub title: String,
    pub paragraphs: Vec<Paragraph>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paragraph {
    /// The hanging tag of a `.TP`/`.IP`/`.It` paragraph, if any.
    pub tag: Option<String>,
    /// Body text. Option paragraphs do not repeat the tag here.
    pub text: String,
    /// Present when the tag parsed as a command-line option.
    pub option: Option<OptSpec>,
}

impl Paragraph {
    pub fn kind(&self) -> &'static str {
        if self.option.is_some() {
            "optdesc"
        } else {
            "prose"
        }
    }

    /// Tag and body joined for display.
    pub fn display_text(&self) -> String {
        match &self.tag {
            Some(tag) if !self.text.is_empty() => format!("{tag}\n{}", self.text),
            Some(tag) => tag.clone(),
            None => self.text.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArgPolicy {
    None,
    Required,
    Optional,
}

impl ArgPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Required => "required",
            Self::Optional => "optional",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "none" => Self::None,
            "required" => Self::Required,
            "optional" => Self::Optional,
            _ => return None,
        })
    }
}

/// One documented option: `-n, --lines=[-]NUM` gives shorts `["-n"]`,
/// longs `["--lines"]`, policy `Required`, arg name `[-]NUM`.
/// Single-dash long options (`-name`) and key options (`bs=`) go in `longs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptSpec {
    pub shorts: Vec<String>,
    pub longs: Vec<String>,
    pub arg_policy: ArgPolicy,
    pub arg_name: Option<String>,
}

impl OptSpec {
    pub fn spellings(&self) -> impl Iterator<Item = &str> {
        self.shorts
            .iter()
            .chain(self.longs.iter())
            .map(String::as_str)
    }

    /// `-c, --checksum` style header for search output.
    pub fn header(&self) -> String {
        self.spellings().collect::<Vec<_>>().join(", ")
    }
}
