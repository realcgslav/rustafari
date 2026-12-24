//! Parser HTML zgodny z algorytmem WHATWG.

mod foreign;
mod tokenizer;
mod tree;
mod xml;

pub use tokenizer::Tag;
pub use tree::{Growth, HIDDEN, Parser, update_selected_content};

use rf_dom::Document;

/// Parsuje cały dokument bez wykonywania skryptów.
pub fn parse(input: &str) -> Document {
    finish(Parser::new(input, false))
}

/// Strona z sieci w przeglądarce, w której działają skrypty, choćby sama żadnego nie miała: treść `<noscript>` jej nie dotyczy.
pub fn page(input: &str, xml: bool) -> Document {
    finish(if xml { Parser::xml(input, true) } else { Parser::new(input, true) })
}

/// To samo dla strony XHTML.
pub fn parse_xml(input: &str) -> Document {
    finish(Parser::xml(input, false))
}

/// Reads a single start tag, for example `<img src=a.png>`.
pub fn start_tag(input: &str) -> Option<Tag> {
    match tokenizer::Tokenizer::new(input).next(false) {
        tokenizer::Token::Start(t) => Some(t),
        _ => None,
    }
}

fn finish(mut p: Parser) -> Document {
    while p.run().is_some() {}
    p.doc.shrink();
    p.doc
}
