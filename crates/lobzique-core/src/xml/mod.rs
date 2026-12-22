//! XML parsing to the specification (docs/xml.md), and XML, XHTML and HTML output
//! as libxml2 writes it for Nokogiri, over the arena DOM.

mod cursor;
mod dtd;
mod error;
mod html;
mod html_entities;
mod input;
mod parse;
#[cfg(test)]
mod parse_tests;
mod serialize;
#[cfg(test)]
mod tests;
mod tokenizer;

pub use error::{Code, Level, ParseError};
pub use input::{detect_encoding, named_encoding, Encoding, Input};
pub use parse::{
    namespaces_in_scope, parse_document, DocumentParser, FragmentParser, ParseOptions, Parsed,
    ParsedFragment,
};
pub use serialize::{save_options, write, HtmlUnsupported, Output};
pub use tokenizer::{Event, Tokenizer};
