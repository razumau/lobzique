//! `XML::SAX::Parser` has no native state. Here is what its handlers are in
//! Nokogiri: the calls to the `SAX::Document`.

use super::SAX;
use crate::xml::node::utf8_string;
use lobzique_core::xml::{Level, SaxEvent, SaxName};
use magnus::{method, prelude::*, value::Lazy, Error, RClass, RObject, RString, Ruby, Value};

pub static PARSER: Lazy<RClass> = Lazy::new(|ruby| {
    ruby.get_inner(&SAX)
        .define_class("Parser", ruby.class_object())
        .unwrap()
});

/// Private and needed only for subclasses that call it.
fn initialize_native(rb_self: Value) -> Value {
    rb_self
}

/// The `SAX::Document`. The caller can replace it during the parse.
pub fn handler(parser: Value) -> Result<Value, Error> {
    RObject::try_convert(parser)?.ivar_get("@document")
}

/// Calls the method of the `SAX::Document` for the event.
pub fn deliver(ruby: &Ruby, parser: Value, event: SaxEvent) -> Result<(), Error> {
    let document = handler(parser)?;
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
                let class: RClass = ruby.get_inner(&PARSER).const_get("Attribute")?;
                for attribute in attributes {
                    let (local, prefix, uri) = name_strings(ruby, attribute.name);
                    let value = string(attribute.value);
                    list.push(class.new_instance((local, prefix, uri, value))?)?;
                }
            }
            let definitions = ruby.ary_new_capa(namespaces.len());
            for (prefix, uri) in namespaces {
                definitions.push((prefix.map(string), string(uri)))?;
            }
            let (local, prefix, uri) = name_strings(ruby, name);
            let arguments = (local, list, prefix, uri, definitions);
            document.funcall("start_element_namespace", arguments)?
        }
        SaxEvent::EndElement(name) => {
            document.funcall("end_element_namespace", name_strings(ruby, name))?
        }
        SaxEvent::Characters(text) => document.funcall("characters", (string(text),))?,
        SaxEvent::CData(text) => document.funcall("cdata_block", (string(text),))?,
        SaxEvent::Comment(text) => document.funcall("comment", (string(text),))?,
        SaxEvent::ProcessingInstruction { target, data } => {
            let arguments = (string(target), data.map(string));
            document.funcall("processing_instruction", arguments)?
        }
        SaxEvent::Reference { name, content } => {
            let content = content.map(|content| utf8_string(ruby, content.as_bytes()));
            document.funcall("reference", (string(name), content))?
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

fn name_strings(ruby: &Ruby, name: SaxName) -> (RString, Option<RString>, Option<RString>) {
    let string = |text: String| utf8_string(ruby, text);
    (
        string(name.local),
        name.prefix.map(string),
        name.uri.map(string),
    )
}

pub fn init(ruby: &Ruby) -> Result<(), Error> {
    let class = ruby.get_inner(&PARSER);
    class.define_private_method("initialize_native", method!(initialize_native, 0))?;
    Ok(())
}
