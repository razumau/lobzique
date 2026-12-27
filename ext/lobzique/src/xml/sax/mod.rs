pub mod parser;
pub mod parser_context;
pub mod push_parser;

use crate::XML;
use magnus::{value::Lazy, Error, Module, RModule, Ruby};

pub static SAX: Lazy<RModule> =
    Lazy::new(|ruby| ruby.get_inner(&XML).define_module("SAX").unwrap());

pub fn init(ruby: &Ruby) -> Result<(), Error> {
    parser::init(ruby)?;
    parser_context::init(ruby)?;
    push_parser::init(ruby)
}
