use super::document;
use super::node::{finish_new, NODE};
use crate::support::c_string;
use crate::XML;
use magnus::{method, prelude::*, value::Lazy, Error, RClass, Ruby, Value};

pub static ENTITY_REFERENCE: Lazy<RClass> = Lazy::new(|ruby| {
    ruby.get_inner(&XML)
        .define_class("EntityReference", ruby.get_inner(&NODE))
        .unwrap()
});

/// `EntityReference.new(document, name, *rest)`.
fn new(ruby: &Ruby, class: RClass, args: &[Value]) -> Result<Value, Error> {
    ruby.check_arity(args.len(), 2..)?;
    let document = document::unwrap(ruby, args[0])?;
    let mut name = c_string(args[1])?;
    // libxml2's `xmlNewReference` takes `&name;` too.
    if name.first() == Some(&b'&') {
        name.remove(0);
        name.pop_if(|last| *last == b';');
    }
    let id = document::with_arena_mut(ruby, document, |arena| arena.create_entity_reference(name))?;
    finish_new(ruby, document, id, class, args)
}

pub fn init(ruby: &Ruby) -> Result<(), Error> {
    let class = ruby.get_inner(&ENTITY_REFERENCE);
    class.define_singleton_method("new", method!(new, -1))?;
    Ok(())
}
