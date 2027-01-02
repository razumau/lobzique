//! HTML parsing and serialization as Nokogiri::HTML5 does them, over the
//! arena DOM.

mod parse;
mod selectedcontent;
mod serialize;
#[cfg(test)]
mod tests;

pub use parse::{
    doctype_quirks_mode, parse_document, parse_fragment, parse_in_context, quirks_mode_for_doctype,
    Context, ContextError, ContextNamespace, DocumentParser, FragmentParser, LimitError, Options,
    ParseError, Parsed, ParsedFragment, QuirksMode,
};
pub use serialize::{prepend_newline, serialize};

use crate::dom::QualName;
use html5ever::ns;

const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input",
    "keygen", "link", "meta", "param", "source", "track", "wbr",
];

fn is_void(name: &QualName) -> bool {
    is_html(name) && VOID_ELEMENTS.contains(&&*name.local)
}

/// Whether an element counts as HTML for Nokogiri. Nokogiri gives HTML elements
/// no namespace: they are in the HTML namespace or in none.
fn is_html(name: &QualName) -> bool {
    name.ns == ns!(html) || name.ns == ns!()
}
