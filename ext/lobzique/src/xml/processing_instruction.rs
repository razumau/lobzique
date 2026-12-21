use super::document;
use super::node::{finish_new, NODE};
use crate::support::c_string;
use crate::XML;
use magnus::{method, prelude::*, value::Lazy, Error, RClass, Ruby, Value};

pub static PROCESSING_INSTRUCTION: Lazy<RClass> = Lazy::new(|ruby| {
    ruby.get_inner(&XML)
        .define_class("ProcessingInstruction", ruby.get_inner(&NODE))
        .unwrap()
});

/// `ProcessingInstruction.new(document, name, content, *rest)`.
fn new(ruby: &Ruby, class: RClass, args: &[Value]) -> Result<Value, Error> {
    ruby.check_arity(args.len(), 3..)?;
    let document = document::unwrap(ruby, args[0])?;
    let (target, data) = (c_string(args[1])?, c_string(args[2])?);
    let id = document::with_arena_mut(ruby, document, |arena| {
        arena.create_processing_instruction(target, data)
    })?;
    finish_new(ruby, document, id, class, args)
}

pub fn init(ruby: &Ruby) -> Result<(), Error> {
    let class = ruby.get_inner(&PROCESSING_INSTRUCTION);
    class.define_singleton_method("new", method!(new, -1))?;
    Ok(())
}
