//! `XML::SAX::Parser` has no native state. Here is what its handlers are in
//! Nokogiri: the calls to the `SAX::Document`.

use super::SAX;
use crate::xml::node::utf8_string;
use lobzique_core::xml::{Level, SaxEvent, SaxName};
use magnus::{
    method, prelude::*, value::Lazy, Error, RClass, RObject, RString, Ruby, StaticSymbol, Value,
};

pub static PARSER: Lazy<RClass> = Lazy::new(|ruby| {
    ruby.get_inner(&SAX)
        .define_class("Parser", ruby.class_object())
        .unwrap()
});

// For each event, a lookup of the name would take as long as the call.
static DOCUMENT: Lazy<StaticSymbol> = Lazy::new(|ruby| ruby.sym_new("@document"));
static ATTRIBUTE: Lazy<StaticSymbol> = Lazy::new(|ruby| ruby.sym_new("Attribute"));
static START_ELEMENT: Lazy<StaticSymbol> =
    Lazy::new(|ruby| ruby.sym_new("start_element_namespace"));
static END_ELEMENT: Lazy<StaticSymbol> = Lazy::new(|ruby| ruby.sym_new("end_element_namespace"));
static CHARACTERS: Lazy<StaticSymbol> = Lazy::new(|ruby| ruby.sym_new("characters"));
static CDATA_BLOCK: Lazy<StaticSymbol> = Lazy::new(|ruby| ruby.sym_new("cdata_block"));
static COMMENT: Lazy<StaticSymbol> = Lazy::new(|ruby| ruby.sym_new("comment"));
static PROCESSING_INSTRUCTION: Lazy<StaticSymbol> =
    Lazy::new(|ruby| ruby.sym_new("processing_instruction"));
static REFERENCE: Lazy<StaticSymbol> = Lazy::new(|ruby| ruby.sym_new("reference"));

/// Private and needed only for subclasses that call it.
fn initialize_native(rb_self: Value) -> Value {
    rb_self
}

/// The `SAX::Document`. The caller can replace it during the parse.
pub fn handler(ruby: &Ruby, parser: Value) -> Result<Value, Error> {
    RObject::try_convert(parser)?.ivar_get(ruby.get_inner(&DOCUMENT))
}

/// Calls the method of the `SAX::Document` for the event.
pub fn deliver(ruby: &Ruby, parser: Value, event: SaxEvent) -> Result<(), Error> {
    let document = handler(ruby, parser)?;
    let string = |text: String| utf8_string(ruby, text);
    let _: Value = match event {
        SaxEvent::Declaration {
            version,
            encoding,
            standalone,
        } => {
            let standalone = standalone.map(|yes| if yes { "yes" } else { "no" });
            let arguments = (
                string(version),
                encoding.map(string),
                standalone.map(|standalone| utf8_string(ruby, standalone)),
            );
            document.funcall("xmldecl", arguments)?
        }
        SaxEvent::StartDocument => document.funcall("start_document", ())?,
        SaxEvent::StartElement {
            name,
            attributes,
            namespaces,
        } => {
            let list = ruby.ary_new_capa(attributes.len());
            if !attributes.is_empty() {
                let class: RClass = ruby
                    .get_inner(&PARSER)
                    .const_get(ruby.get_inner(&ATTRIBUTE))?;
                for attribute in attributes {
                    let (local, prefix, uri) = name_strings(ruby, &attribute.name);
                    let value = string(attribute.value);
                    list.push(class.new_instance((local, prefix, uri, value))?)?;
                }
            }
            let definitions = ruby.ary_new_capa(namespaces.len());
            for (prefix, uri) in namespaces {
                definitions.push((prefix.map(string), string(uri)))?;
            }
            let (local, prefix, uri) = name_strings(ruby, &name);
            let arguments = (local, list, prefix, uri, definitions);
            document.funcall(ruby.get_inner(&START_ELEMENT), arguments)?
        }
        SaxEvent::EndElement(name) => {
            document.funcall(ruby.get_inner(&END_ELEMENT), name_strings(ruby, &name))?
        }
        SaxEvent::Characters(text) => {
            document.funcall(ruby.get_inner(&CHARACTERS), (string(text),))?
        }
        SaxEvent::CData(text) => document.funcall(ruby.get_inner(&CDATA_BLOCK), (string(text),))?,
        SaxEvent::Comment(text) => document.funcall(ruby.get_inner(&COMMENT), (string(text),))?,
        SaxEvent::ProcessingInstruction { target, data } => {
            let arguments = (string(target), data.map(string));
            document.funcall(ruby.get_inner(&PROCESSING_INSTRUCTION), arguments)?
        }
        SaxEvent::Reference { name, content } => {
            let content = content.map(|content| utf8_string(ruby, content.as_bytes()));
            document.funcall(ruby.get_inner(&REFERENCE), (string(name), content))?
        }
        SaxEvent::Error(error) => {
            let method = match error.level {
                Level::Warning => "warning",
                Level::Error | Level::Fatal => "error",
            };
            document.funcall(method, (string(error.message),))?
        }
    };
    Ok(())
}

fn name_strings(ruby: &Ruby, name: &SaxName) -> (RString, Option<RString>, Option<RString>) {
    let string = |text: &String| utf8_string(ruby, text);
    (
        string(&name.local),
        name.prefix.as_ref().map(string),
        name.uri.as_ref().map(string),
    )
}

pub fn init(ruby: &Ruby) -> Result<(), Error> {
    let class = ruby.get_inner(&PARSER);
    class.define_private_method("initialize_native", method!(initialize_native, 0))?;
    Ok(())
}
