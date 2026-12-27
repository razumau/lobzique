//! The XML parser behind `Document.read_memory` and `Node#in_context`.

use super::document::{self, wrap_document};
use super::input::decode_input;
use super::node::optional_c_string;
use super::node::Node;
use super::node_set;
use super::syntax_error::{self, XmlError};
use crate::support::{call_initialize, check_interrupts, string_bytes};
use crate::XML;
use lobzique_core::xml::{
    namespaces_in_scope, Decoder, DocumentParser, FragmentParser, ParseError, ParseOptions, Parsed,
};
use magnus::{
    method, prelude::*, typed_data::Obj, Error, Exception, RArray, RClass, RString, Ruby, Value,
};

pub const RECOVER: i32 = 1;
const NOBLANKS: i32 = 1 << 8;
pub const HUGE: i32 = 1 << 19;

pub fn parse_options(options: i32) -> ParseOptions {
    ParseOptions {
        no_blanks: options & NOBLANKS != 0,
        huge: options & HUGE != 0,
        recover: options & RECOVER != 0,
    }
}

/// `Document.read_memory(input, url, encoding, options)`.
fn read_memory(
    ruby: &Ruby,
    class: RClass,
    input: Value,
    url: Value,
    encoding: Value,
    options: i32,
) -> Result<Value, Error> {
    let bytes = string_bytes(RString::try_convert(input)?);
    let errors = ruby.ary_new();
    let label = optional_c_string(encoding)?;
    let (mut parsed, is_labelled) =
        parse_bytes(ruby, &bytes, label.as_deref(), url, options, errors)?;
    if options & RECOVER == 0 && !parsed.is_well_formed() {
        return Err(aggregate(ruby, errors)?);
    }
    if is_labelled {
        parsed.document.set_encoding(label);
    }
    let document = wrap_document(ruby, class, parsed.document)?;
    call_initialize(document, &[])?;
    let object = Obj::<Node>::try_convert(document)?;
    object.ivar_set("@url", url)?;
    object.ivar_set("@errors", errors)?;
    Ok(document)
}

/// Parses a whole document. Also says whether it was in the encoding that `label`
/// names.
pub fn parse_bytes(
    ruby: &Ruby,
    bytes: &[u8],
    label: Option<&[u8]>,
    url: Value,
    options: i32,
    errors: RArray,
) -> Result<(Parsed, bool), Error> {
    let options = parse_options(options);
    let decoded = decode_input(ruby, bytes, label, options.recover, url, errors)?;
    let mut parser = DocumentParser::new(decoded.input, options);
    while parser.step() {
        check_interrupts()?;
    }
    let mut parsed = parser.finish();
    if decoded.is_unsupported {
        // Output in it is impossible too.
        parsed.document.set_encoding(None);
    }
    append_errors(ruby, errors, &parsed.errors, url)?;
    Ok((parsed, decoded.is_labelled))
}

/// The parse of `Node#in_context` in an XML document. The top-level nodes come
/// back unlinked. The errors go to the `@errors` of the document.
pub fn in_context(ruby: &Ruby, node: &Node, input: Value, options: i32) -> Result<Value, Error> {
    let bytes = string_bytes(RString::try_convert(input)?);
    let options = parse_options(options);
    let namespaces = node.with_arena(ruby, namespaces_in_scope)?;
    let mut decoder = Decoder::utf8();
    if options.recover {
        decoder = decoder.recovering();
    }
    let mut parser = FragmentParser::new(decoder.decode(bytes, true), namespaces, options);
    while parser.step() {
        check_interrupts()?;
    }
    let (fragment, parse_errors) = parser.finish();
    // The current document of the node. Another thread may have changed
    // it during the parse.
    let document = node.document(ruby)?;
    let ids = document::with_arena_mut(ruby, document, move |arena| fragment.import(arena))?;
    let errors = document.ivar_get::<_, RArray>("@errors")?;
    append_errors(ruby, errors, &parse_errors, ruby.qnil().as_value())?;
    node_set::wrap(ruby, document, ids)
}

pub fn syntax_error_class(ruby: &Ruby) -> Result<RClass, Error> {
    ruby.get_inner(&XML).const_get("SyntaxError")
}

pub fn append_errors(
    ruby: &Ruby,
    array: RArray,
    errors: &[ParseError],
    file: Value,
) -> Result<(), Error> {
    for error in errors {
        array.push(wrap_error(ruby, error, file)?)?;
    }
    Ok(())
}

/// The `XML::SyntaxError` for an error of the core.
pub fn wrap_error(ruby: &Ruby, error: &ParseError, file: Value) -> Result<Exception, Error> {
    let error = XmlError {
        domain: error.code.domain(),
        code: error.code as i32,
        message: &error.message,
        level: error.level as i32,
        file,
        line: error.line,
        column: error.column,
        str1: None,
        path: None,
    };
    syntax_error::wrap(ruby, syntax_error_class(ruby)?, &error)
}

pub fn aggregate(ruby: &Ruby, errors: RArray) -> Result<Error, Error> {
    let error: Value = syntax_error_class(ruby)?.funcall("aggregate", (errors,))?;
    Ok(Error::from(
        magnus::Exception::from_value(error).expect("aggregate returns an exception"),
    ))
}

pub fn init(ruby: &Ruby) -> Result<(), Error> {
    let class = ruby.get_inner(&document::DOCUMENT);
    class.define_singleton_method("read_memory", method!(read_memory, 4))?;
    Ok(())
}
