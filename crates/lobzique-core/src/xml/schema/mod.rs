//! `XML::Schema`: validation of the arena by XSD 1.0. What is validated is the tree
//! that the caller reads, not a text that another parser could read differently.
//! Schema documents go through the same parser.
//!
//! `source` loads them, `syntax` checks them against the schema for schemas, `compile`
//! makes `components` of them, and `validate` walks a document.

mod compile;
mod components;
mod content;
mod identity;
mod pattern;
mod simple;
mod source;
mod syntax;
#[cfg(test)]
mod tests;
mod unicode;
mod validate;
mod value;

use crate::dom::{Document, NodeId};
use std::borrow::Cow;
use std::fmt;

pub use source::SchemaFiles;

/// Validation stops after this many violations. More of them can't make a document
/// valid, and each takes time and memory that its sender chooses.
const MAX_VIOLATIONS: usize = if cfg!(miri) { 10 } else { 1000 };

/// How much of a value or name a message has, in characters
const MAX_SHOWN: usize = 200;

/// Why a document is not a usable schema.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemaError {
    pub message: String,
    /// The document at fault, if it is a file.
    pub file: Option<String>,
    /// In that document. 0 if no line is at fault.
    pub line: u32,
}

impl SchemaError {
    fn new(message: impl Into<String>) -> SchemaError {
        SchemaError {
            message: message.into(),
            file: None,
            line: 0,
        }
    }
}

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SchemaError {}

/// A way in which a document is not valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    /// The element at fault, if there is one.
    pub node: Option<NodeId>,
    /// The `xmlParserErrors` of libxml2 for it
    pub code: i32,
    pub message: String,
}

#[derive(Debug)]
pub struct Schema {
    components: components::Components,
    warnings: Vec<SchemaError>,
}

impl Schema {
    /// Compiles the schema in `document`, whose URL is `base`, with the local files
    /// that it includes and imports. Nothing is loaded from the network.
    pub fn new(document: &Document, base: Option<&str>) -> Result<Schema, SchemaError> {
        Schema::with_files(document, base, &source::Disk)
    }

    /// Like [`Schema::new`], but includes and imports what `files` has.
    pub fn with_files(
        document: &Document,
        base: Option<&str>,
        files: &dyn SchemaFiles,
    ) -> Result<Schema, SchemaError> {
        let sources = source::Sources::load(document, base, files)?;
        Ok(Schema {
            components: compile::compile(&sources)?,
            warnings: sources.warnings,
        })
    }

    /// The imports that were skipped.
    pub fn warnings(&self) -> &[SchemaError] {
        &self.warnings
    }

    /// The violations in the document, up to a limit. None means that it is valid.
    pub fn validate(&self, document: &Document) -> Vec<Violation> {
        validate::validate(&self.components, document)
    }
}

/// What is wrong with a value or an element, before it is told which one
#[derive(Debug)]
struct Fault {
    code: i32,
    message: String,
}

impl Fault {
    fn new(code: i32, message: impl Into<String>) -> Fault {
        Fault {
            code,
            message: message.into(),
        }
    }
}

fn shown(text: &str) -> Cow<'_, str> {
    match text.char_indices().nth(MAX_SHOWN) {
        Some((end, _)) => Cow::Owned(format!("{}…", &text[..end])),
        None => Cow::Borrowed(text),
    }
}

/// The `XML_SCHEMAV_*` codes of libxml2
mod code {
    pub const INTERNAL: i32 = 1818;
    pub const DATATYPE: i32 = 1824;
    pub const DATATYPE_UNION: i32 = 1826;
    pub const ATTRIBUTE_OF_SIMPLE_TYPE: i32 = 1827;
    pub const ELEMENT_IN_SIMPLE_TYPE: i32 = 1828;
    pub const LENGTH: i32 = 1830;
    pub const MIN_LENGTH: i32 = 1831;
    pub const MAX_LENGTH: i32 = 1832;
    pub const MIN_INCLUSIVE: i32 = 1833;
    pub const MAX_INCLUSIVE: i32 = 1834;
    pub const MIN_EXCLUSIVE: i32 = 1835;
    pub const MAX_EXCLUSIVE: i32 = 1836;
    pub const TOTAL_DIGITS: i32 = 1837;
    pub const FRACTION_DIGITS: i32 = 1838;
    pub const PATTERN: i32 = 1839;
    pub const ENUMERATION: i32 = 1840;
    pub const NOT_EMPTY: i32 = 1841;
    pub const ELEMENT_IN_SIMPLE_CONTENT: i32 = 1842;
    pub const TEXT: i32 = 1843;
    pub const UNDECLARED: i32 = 1845;
    pub const ABSTRACT_ELEMENT: i32 = 1846;
    pub const NOT_NILLABLE: i32 = 1847;
    pub const NILLED_CONTENT: i32 = 1848;
    pub const NILLED_FIXED: i32 = 1849;
    pub const TYPE_UNKNOWN: i32 = 1851;
    pub const TYPE_NOT_DERIVED: i32 = 1852;
    pub const FIXED_WITH_ELEMENTS: i32 = 1856;
    pub const FIXED_TEXT: i32 = 1857;
    pub const FIXED_VALUE: i32 = 1858;
    pub const FIXED_ATTRIBUTE: i32 = 1874;
    pub const ATTRIBUTE: i32 = 1866;
    pub const ATTRIBUTE_NOT_IN_WILDCARD: i32 = 1867;
    pub const ATTRIBUTE_MISSING: i32 = 1868;
    pub const SEVERAL_IDS: i32 = 1869;
    pub const CONTENT: i32 = 1871;
    pub const NO_ROOT: i32 = 1872;
    pub const ABSTRACT_TYPE: i32 = 1876;
    pub const IDENTITY: i32 = 1877;
    pub const WILDCARD: i32 = 1878;
    pub const REFERENCE: i32 = 1879;
}
