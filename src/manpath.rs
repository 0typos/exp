//! Page resolution with `man -w` semantics: manpath discovery, section
//! search order, decompression, and `.so` redirects.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ResolveError {
    #[error("no manual entry for {name}{}", section.as_deref().map(|s| format!("({s})")).unwrap_or_default())]
    NotFound {
        name: String,
        section: Option<String>,
    },
    #[error("cannot read {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot decompress {path} with {tool}: {source}")]
    Decompress {
        path: PathBuf,
        tool: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("too many .so redirects starting from {0}")]
    RedirectLoop(PathBuf),
}

/// A resolved page file on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageFile {
    pub name: String,
    pub section: String,
    pub path: PathBuf,
}

/// Default `MANSECT` search order from man-db.
const DEFAULT_SECTIONS: &[&str] = &["1", "n", "l", "8", "3", "0", "2", "5", "4", "9", "6", "7"];

#[derive(Debug, Clone)]
pub struct Resolver {
    dirs: Vec<PathBuf>,
    sections: Vec<String>,
}

impl Resolver {
    /// Only the given manpath roots; never consults the host environment.
    pub fn with_dirs(dirs: Vec<PathBuf>) -> Self {
        Self {
            dirs,
            sections: DEFAULT_SECTIONS.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// Manpath from `$MANPATH`, or derived from `$PATH` plus the usual
    /// system roots, as `manpath(1)` does. `$MANSECT` overrides the order.
    pub fn from_env() -> Self {
        let mut dirs = Vec::new();
        let manpath = std::env::var("MANPATH").unwrap_or_default();
        let use_system = manpath.is_empty()
            || manpath.starts_with(':')
            || manpath.ends_with(':')
            || manpath.contains("::");
        for d in manpath.split(':').filter(|d| !d.is_empty()) {
            push_unique(&mut dirs, PathBuf::from(d));
        }
        if use_system {
            for bin in std::env::var("PATH").unwrap_or_default().split(':') {
                let Some(prefix) = Path::new(bin).parent() else {
                    continue;
                };
                for cand in [prefix.join("share/man"), prefix.join("man")] {
                    if cand.is_dir() {
                        push_unique(&mut dirs, cand);
                    }
                }
            }
            for sys in [
                "/usr/local/share/man",
                "/usr/local/man",
                "/usr/share/man",
                "/usr/man",
            ] {
                let p = PathBuf::from(sys);
                if p.is_dir() {
                    push_unique(&mut dirs, p);
                }
            }
        }
        let sections = match std::env::var("MANSECT") {
            Ok(s) if !s.is_empty() => s.split(':').map(String::from).collect(),
            _ => DEFAULT_SECTIONS.iter().map(|s| s.to_string()).collect(),
        };
        Self { dirs, sections }
    }

    pub fn dirs(&self) -> &[PathBuf] {
        &self.dirs
    }

    /// Find the first page named `name`, optionally restricted to a section.
    pub fn find(&self, name: &str, section: Option<&str>) -> Result<PageFile, ResolveError> {
        let sections: Vec<&str> = match section {
            Some(s) => vec![s],
            None => self.sections.iter().map(String::as_str).collect(),
        };
        for sec in sections {
            for dir in &self.dirs {
                if let Some(found) = find_in(dir, name, sec) {
                    return Ok(found);
                }
            }
        }
        Err(ResolveError::NotFound {
            name: name.to_string(),
            section: section.map(String::from),
        })
    }

    /// Every page under every manpath root, for bulk indexing.
    pub fn all_pages(&self) -> Vec<PageFile> {
        let mut out = Vec::new();
        for dir in &self.dirs {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for sec_dir in entries.flatten() {
                let dir_name = sec_dir.file_name().to_string_lossy().to_string();
                let Some(sec) = dir_name.strip_prefix("man") else {
                    continue;
                };
                let Ok(files) = std::fs::read_dir(sec_dir.path()) else {
                    continue;
                };
                for f in files.flatten() {
                    let file_name = f.file_name().to_string_lossy().to_string();
                    if let Some(pf) = page_from_filename(&f.path(), &file_name, sec) {
                        out.push(pf);
                    }
                }
            }
        }
        out.sort_by(|a, b| (&a.name, &a.section).cmp(&(&b.name, &b.section)));
        out
    }
}

fn push_unique(dirs: &mut Vec<PathBuf>, p: PathBuf) {
    if !dirs.contains(&p) {
        dirs.push(p);
    }
}

const COMPRESSION_EXTS: &[&str] = &["", ".gz", ".xz", ".bz2", ".zst", ".lzma", ".Z"];

/// Section suffix for a file named like `name.1p.gz` in `man1`: `1p`.
fn page_from_filename(path: &Path, file_name: &str, dir_sec: &str) -> Option<PageFile> {
    let mut base = file_name;
    for ext in COMPRESSION_EXTS.iter().filter(|e| !e.is_empty()) {
        if let Some(stripped) = base.strip_suffix(ext) {
            base = stripped;
            break;
        }
    }
    let dot = base.rfind('.')?;
    let (name, sec) = (&base[..dot], &base[dot + 1..]);
    if !sec.starts_with(dir_sec) || name.is_empty() {
        return None;
    }
    Some(PageFile {
        name: name.to_string(),
        section: sec.to_string(),
        path: path.to_path_buf(),
    })
}

/// `3ssl` lives in `man3`, `1p` in `man1`, `n` in `mann`.
fn section_dir(sec: &str) -> String {
    let digits: String = sec.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        format!(
            "man{}",
            sec.chars().next().map(String::from).unwrap_or_default()
        )
    } else {
        format!("man{digits}")
    }
}

fn find_in(dir: &Path, name: &str, sec: &str) -> Option<PageFile> {
    // `man3const/EOF.3const` has its own directory; `man3/SSL_new.3ssl` does not.
    let exact_dir = dir.join(format!("man{sec}"));
    if exact_dir != dir.join(section_dir(sec)) && exact_dir.is_dir() {
        if let Some(found) = find_in_dir(&exact_dir, name, sec) {
            return Some(found);
        }
    }
    find_in_dir(&dir.join(section_dir(sec)), name, sec)
}

fn find_in_dir(sec_dir: &Path, name: &str, sec: &str) -> Option<PageFile> {
    // Exact `name.sec[.ext]` first.
    for ext in COMPRESSION_EXTS {
        let cand = sec_dir.join(format!("{name}.{sec}{ext}"));
        if cand.is_file() {
            return Some(PageFile {
                name: name.to_string(),
                section: sec.to_string(),
                path: cand,
            });
        }
    }
    // Then `name.sec<suffix>[.ext]` such as `foo.3ssl.gz`.
    let entries = std::fs::read_dir(sec_dir).ok()?;
    let prefix = format!("{name}.{sec}");
    let mut matches: Vec<PageFile> = entries
        .flatten()
        .filter_map(|e| {
            let fname = e.file_name().to_string_lossy().to_string();
            if !fname.starts_with(&prefix) {
                return None;
            }
            page_from_filename(&e.path(), &fname, sec).filter(|pf| pf.name == name)
        })
        .collect();
    matches.sort_by(|a, b| a.path.cmp(&b.path));
    matches.into_iter().next()
}

/// Read and decompress a page, following `.so` redirects.
pub fn read_source(path: &Path) -> Result<String, ResolveError> {
    let mut current = path.to_path_buf();
    for _ in 0..8 {
        let text = read_decompressed(&current)?;
        let Some(target) = so_target(&text) else {
            return Ok(text);
        };
        current = resolve_so(&current, target)?;
    }
    Err(ResolveError::RedirectLoop(path.to_path_buf()))
}

fn so_target(text: &str) -> Option<&str> {
    for line in text.lines().take(5) {
        let line = line.trim();
        if line.is_empty() || line.starts_with(".\\\"") || line.starts_with("'\\\"") {
            continue;
        }
        return line.strip_prefix(".so ").map(str::trim);
    }
    None
}

/// `.so man1/git.1` is relative to the manpath root (parent of `manN`).
/// A page under a locale directory (`de/man1/x.1`) may point at the
/// untranslated root, so every ancestor is tried.
fn resolve_so(from: &Path, target: &str) -> Result<PathBuf, ResolveError> {
    let target_path = Path::new(target);
    let bases = if target_path.is_absolute() {
        vec![target_path.to_path_buf()]
    } else {
        let mut bases: Vec<PathBuf> = from
            .ancestors()
            .skip(1)
            .take(4)
            .map(|a| a.join(target_path))
            .collect();
        if let Some(dir) = from.parent() {
            bases.push(dir.join(target_path));
        }
        bases
    };
    for base in bases {
        for ext in COMPRESSION_EXTS {
            let cand = PathBuf::from(format!("{}{ext}", base.display()));
            if cand.is_file() {
                return Ok(cand);
            }
        }
    }
    Err(ResolveError::NotFound {
        name: target.to_string(),
        section: None,
    })
}

fn read_decompressed(path: &Path) -> Result<String, ResolveError> {
    let read_err = |source| ResolveError::Read {
        path: path.to_path_buf(),
        source,
    };
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let bytes = match ext {
        "gz" => {
            let file = std::fs::File::open(path).map_err(read_err)?;
            let mut out = Vec::new();
            flate2::read::GzDecoder::new(file)
                .read_to_end(&mut out)
                .map_err(read_err)?;
            out
        }
        "xz" | "lzma" => external_decompress(path, "xz")?,
        "bz2" => external_decompress(path, "bzip2")?,
        "zst" => external_decompress(path, "zstd")?,
        "Z" => external_decompress(path, "gzip")?,
        _ => std::fs::read(path).map_err(read_err)?,
    };
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn external_decompress(path: &Path, tool: &'static str) -> Result<Vec<u8>, ResolveError> {
    let output = Command::new(tool)
        .arg("-dc")
        .arg(path)
        .output()
        .map_err(|source| ResolveError::Decompress {
            path: path.to_path_buf(),
            tool,
            source,
        })?;
    if !output.status.success() {
        return Err(ResolveError::Decompress {
            path: path.to_path_buf(),
            tool,
            source: std::io::Error::other(String::from_utf8_lossy(&output.stderr).into_owned()),
        });
    }
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixtures() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/man")
    }

    #[test]
    fn finds_page_in_section_search_order() {
        let r = Resolver::with_dirs(vec![fixtures()]);
        let sudo = r.find("sudo", None).expect("sudo(8) is a fixture");
        assert_eq!(sudo.section, "8");
        let git_log = r
            .find("git-log", Some("1"))
            .expect("git-log(1) is a fixture");
        assert!(git_log.path.ends_with("man1/git-log.1"));
        assert!(matches!(
            r.find("nonexistent-command", None),
            Err(ResolveError::NotFound { .. })
        ));
    }

    #[test]
    fn gzip_pages_are_decompressed() {
        let r = Resolver::with_dirs(vec![fixtures()]);
        let head = r.find("head", None).expect("head.1.gz is a fixture");
        let src = read_source(&head.path).expect("gzip decode");
        assert!(
            src.contains(".TH HEAD"),
            "decoded source starts with the TH macro"
        );
    }

    #[test]
    fn section_suffixes_map_to_their_directory() {
        assert_eq!(section_dir("3ssl"), "man3");
        assert_eq!(section_dir("1p"), "man1");
        assert_eq!(section_dir("n"), "mann");
        let dir = tempfile::tempdir().expect("tempdir");
        let man3 = dir.path().join("man3");
        std::fs::create_dir_all(&man3).expect("mkdir");
        std::fs::write(man3.join("SSL_new.3ssl"), ".TH SSL_NEW 3ssl\n").expect("write");
        let r = Resolver::with_dirs(vec![dir.path().to_path_buf()]);
        let found = r
            .find("SSL_new", Some("3ssl"))
            .expect("suffixed section resolves");
        assert!(found.path.ends_with("man3/SSL_new.3ssl"));
        assert_eq!(
            r.find("SSL_new", None)
                .expect("unsuffixed lookup too")
                .section,
            "3ssl"
        );
        let man3const = dir.path().join("man3const");
        std::fs::create_dir_all(&man3const).expect("mkdir");
        std::fs::write(man3const.join("EOF.3const"), ".TH EOF 3const\n").expect("write");
        let found = r
            .find("EOF", Some("3const"))
            .expect("own directory for the suffixed section");
        assert!(found.path.ends_with("man3const/EOF.3const"));
    }

    #[test]
    fn so_redirects_are_followed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let man1 = dir.path().join("man1");
        std::fs::create_dir_all(&man1).expect("mkdir");
        std::fs::write(man1.join("real.1"), ".TH REAL 1\n.SH NAME\nreal\n").expect("write");
        std::fs::write(man1.join("alias.1"), ".so man1/real.1\n").expect("write");
        let src = read_source(&man1.join("alias.1")).expect("redirect");
        assert!(src.contains(".TH REAL"));
    }
}
