//! Shared helpers: an explainer that only sees the vendored fixtures.

use std::path::{Path, PathBuf};

use exsh::explain::Explainer;
use exsh::fish::Completions;
use exsh::knowledge::Knowledge;
use exsh::manpath::Resolver;
use exsh::store::Store;

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/man")
}

/// Fixture manpath and fish completions, in-memory cache, shipped knowledge only.
pub fn explainer() -> Explainer {
    let store = Store::open_in_memory().expect("in-memory sqlite");
    let knowledge = Knowledge::builtin().expect("shipped knowledge parses");
    let fish = Completions::with_dirs(vec![fixtures().join("../fish/completions")]);
    Explainer::new(
        Resolver::with_dirs(vec![fixtures()]),
        Some(store),
        knowledge,
    )
    .with_completions(fish)
}
