//! groff source extraction into the page model.

pub mod lines;
pub mod man;
pub mod mdoc;
pub mod para;
pub mod text;

use crate::page::Page;
use lines::Line;

/// Extract zones and paragraphs from groff source (man(7) or mdoc(7)).
pub fn extract(src: &str) -> Page {
    let lines = lines::preprocess(src);
    if is_mdoc(&lines) {
        mdoc::extract(&lines)
    } else {
        man::extract(&lines)
    }
}

/// The first header or section macro decides the dialect: a man(7) page
/// with a stray `.Sh` late in the file (radiff2(1)) is still man(7).
fn is_mdoc(lines: &[Line]) -> bool {
    lines
        .iter()
        .find_map(|l| match l {
            Line::Request { name, .. } if name == "TH" || name == "SH" => Some(false),
            Line::Request { name, .. } if name == "Dd" || name == "Dt" || name == "Sh" => {
                Some(true)
            }
            _ => None,
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialect_follows_the_first_header_macro() {
        let man = ".TH X 1\n.SH NAME\nx - y\n.SH SEE ALSO\n.Sh WWW\nhttp://x\n";
        let page = extract(man);
        assert_eq!(
            page.zones[0].kind,
            crate::page::ZoneKind::Name,
            "man(7) despite a stray .Sh"
        );
        assert_eq!(page.zones.len(), 2);
        let mdoc = ".Dd today\n.Dt X 1\n.Sh NAME\n.Nm x\n.Nd y\n";
        let page = extract(mdoc);
        assert_eq!(page.zones[0].title, "NAME");
        assert_eq!(page.name, "x");
    }
}
