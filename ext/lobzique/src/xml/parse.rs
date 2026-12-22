//! The XML parser behind `Document.read_memory` and `Node#in_context`.

use super::document::{self, wrap_document};
use super::node::optional_c_string;
use super::node::Node;
use super::node_set;
use super::syntax_error::{self, XmlError};
use crate::support::{call_initialize, check_interrupts, string_bytes};
use crate::XML;
use lobzique_core::xml::{
    detect_encoding, named_encoding, namespaces_in_scope, DocumentParser, Encoding, FragmentParser,
    Input, ParseError, ParseOptions,
};
use magnus::{method, prelude::*, typed_data::Obj, Error, RArray, RClass, RString, Ruby, Value};

const RECOVER: i32 = 1;
const NOBLANKS: i32 = 1 << 8;
const HUGE: i32 = 1 << 19;

pub fn parse_options(options: i32) -> ParseOptions {
    ParseOptions {
        no_blanks: options & NOBLANKS != 0,
        huge: options & HUGE != 0,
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
    let (input, is_labelled) = decode_input(ruby, &bytes, label.as_deref(), url, errors)?;

    let mut parser = DocumentParser::new(input, parse_options(options));
    while parser.step() {
        check_interrupts()?;
    }
    let mut parsed = parser.finish();
    append_errors(ruby, errors, &parsed.errors, url)?;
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

/// The input to parse, decoded from the encoding that the caller names or else
/// the one it declares. Returns whether the caller's was used.
pub fn decode_input(
    ruby: &Ruby,
    bytes: &[u8],
    label: Option<&[u8]>,
    url: Value,
    errors: RArray,
) -> Result<(Input, bool), Error> {
    if let Some(label) = label {
        let name = String::from_utf8_lossy(label);
        if let Some(input) = decode(ruby, bytes, named_encoding(&name, bytes))? {
            return Ok((input, true));
        }
        // As in libxml2, which then looks for another encoding.
        let message = format!("Unsupported encoding: {name}");
        errors.push(syntax_error::wrap(
            ruby,
            syntax_error_class(ruby)?,
            &XmlError {
                domain: 1,
                code: 32,
                message: &message,
                level: 1,
                file: url,
                line: 0,
                column: 0,
                str1: Some(label),
            },
        )?)?;
    }
    let detected = detect_encoding(bytes);
    let name = match &detected {
        Encoding::Other(name) => name.clone(),
        _ => String::new(),
    };
    let input = decode(ruby, bytes, detected)?.unwrap_or_else(|| Input::unsupported(&name));
    Ok((input, false))
}

/// `None` for an encoding that Ruby cannot transcode from either.
fn decode(ruby: &Ruby, bytes: &[u8], encoding: Encoding) -> Result<Option<Input>, Error> {
    let name = match encoding {
        Encoding::Utf8 => return Ok(Some(Input::utf8(bytes.to_vec()))),
        Encoding::Utf16Le => return Ok(Some(Input::utf16(bytes, false))),
        Encoding::Utf16Be => return Ok(Some(Input::utf16(bytes, true))),
        Encoding::Contradicted(name) => return Ok(Some(Input::contradicted(&name))),
        Encoding::Other(name) => name,
    };
    let transcoded: Option<(RString, bool)> = ruby
        .get_inner(&document::DOCUMENT)
        .funcall("transcode", (ruby.str_from_slice(bytes), name))?;
    let Some((text, is_complete)) = transcoded else {
        return Ok(None);
    };
    let text = string_bytes(text);
    if is_complete {
        return Ok(Some(Input::utf8(text)));
    }
    let text = String::from_utf8_lossy(&text).into_owned();
    Ok(Some(Input::undecodable_after(text)))
}

/// The parse of `Node#in_context` in an XML document. The top-level nodes come
/// back unlinked. The errors go to the `@errors` of the document.
pub fn in_context(ruby: &Ruby, node: &Node, input: Value, options: i32) -> Result<Value, Error> {
    let bytes = string_bytes(RString::try_convert(input)?);
    let options = parse_options(options);
    let namespaces = node.with_arena(ruby, namespaces_in_scope)?;
    let mut parser = FragmentParser::new(Input::utf8(bytes), namespaces, options);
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

fn syntax_error_class(ruby: &Ruby) -> Result<RClass, Error> {
    ruby.get_inner(&XML).const_get("SyntaxError")
}

pub fn append_errors(
    ruby: &Ruby,
    array: RArray,
    errors: &[ParseError],
    file: Value,
) -> Result<(), Error> {
    let class = syntax_error_class(ruby)?;
    for error in errors {
        let error = XmlError {
            domain: error.code.domain(),
            code: error.code as i32,
            message: &error.message,
            level: error.level as i32,
            file,
            line: error.line,
            column: error.column,
            str1: None,
        };
        array.push(syntax_error::wrap(ruby, class, &error)?)?;
    }
    Ok(())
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
