//! Parser HTML zgodny z algorytmem WHATWG.

mod foreign;
mod tokenizer;
mod tree;

pub use tree::{Parser, update_selected_content};

use rf_dom::Document;

/// Parsuje cały dokument bez wykonywania skryptów.
pub fn parse(input: &str) -> Document {
    let mut p = Parser::new(input, false);
    while p.run().is_some() {}
    p.doc.shrink();
    p.doc
}
