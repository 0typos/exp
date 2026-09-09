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

fn is_mdoc(lines: &[Line]) -> bool {
    lines.iter().take(200).any(
        |l| matches!(l, Line::Request { name, .. } if name == "Dd" || name == "Dt" || name == "Sh"),
    )
}
