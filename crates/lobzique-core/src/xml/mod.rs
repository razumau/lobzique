//! XML parsing to the specification (docs/xml.md), and XML, XHTML and HTML output
//! as libxml2 writes it for Nokogiri, over the arena DOM.

mod c14n;
#[cfg(test)]
mod c14n_tests;
mod cursor;
mod dtd;
mod error;
mod events;
mod html;
mod html_entities;
mod input;
mod lookup;
mod parse;
#[cfg(test)]
mod parse_tests;
mod reader;
#[cfg(test)]
mod reader_tests;
mod sax;
#[cfg(test)]
mod sax_tests;
mod schema;
mod serialize;
#[cfg(test)]
mod tests;
mod tokenizer;
mod uri;

pub use c14n::{
    canonicalize, namespace_axis, C14nError, C14nMode, C14nOptions, C14nSubset, NodeSubset,
};
pub use error::{Code, Level, ParseError};
pub use input::{detect_encoding, named_encoding, Decoder, Detector, Encoding, Input};
pub use parse::{
    namespaces_in_scope, parse_document, DocumentParser, FragmentParser, ParseOptions, Parsed,
    ParsedFragment,
};
pub use reader::{ReadFailed, Reader, ReaderNodeType, ReaderState};
pub use sax::{SaxAttribute, SaxEvent, SaxName, SaxParser};
pub use schema::{Schema, SchemaError, SchemaFiles, Violation};
pub use serialize::{save_options, write, HtmlUnsupported, Output};
pub use tokenizer::{Event, Tokenizer};
