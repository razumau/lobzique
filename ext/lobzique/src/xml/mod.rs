pub mod attr;
mod c14n;
pub mod cdata;
pub mod comment;
pub mod document;
pub mod document_fragment;
pub mod dtd;
pub mod entity_reference;
pub mod input;
pub mod namespace;
pub mod node;
pub mod node_set;
pub mod parse;
pub mod processing_instruction;
pub mod reader;
pub mod sax;
mod schema;
pub mod syntax_error;
pub mod text;
pub mod xpath_context;

use crate::XML;
use magnus::{value::Lazy, Error, Module, RClass, Ruby};
use node::NODE;

// Nokogiri defines these two in nokogiri.c, with no native methods.
pub static ELEMENT: Lazy<RClass> = Lazy::new(|ruby| {
    ruby.get_inner(&XML)
        .define_class("Element", ruby.get_inner(&NODE))
        .unwrap()
});
pub static CHARACTER_DATA: Lazy<RClass> = Lazy::new(|ruby| {
    ruby.get_inner(&XML)
        .define_class("CharacterData", ruby.get_inner(&NODE))
        .unwrap()
});

pub fn init(ruby: &Ruby) -> Result<(), Error> {
    namespace::init(ruby)?;
    node::init(ruby)?;
    attr::init(ruby)?;
    dtd::init(ruby)?;
    entity_reference::init(ruby)?;
    ruby.get_inner(&ELEMENT);
    ruby.get_inner(&CHARACTER_DATA);
    comment::init(ruby)?;
    text::init(ruby)?;
    cdata::init(ruby)?;
    document_fragment::init(ruby)?;
    document::init(ruby)?;
    parse::init(ruby)?;
    processing_instruction::init(ruby)?;
    reader::init(ruby)?;
    sax::init(ruby)?;
    schema::init(ruby)?;
    xpath_context::init(ruby)?;
    Ok(())
}
