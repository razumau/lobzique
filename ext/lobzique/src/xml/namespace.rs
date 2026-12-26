use super::node::{utf8_string, Node};
use crate::XML;
use magnus::{
    method, prelude::*, typed_data::Obj, value::Lazy, DataTypeFunctions, Error, RClass, RString,
    Ruby, TypedData, Value,
};

pub static NAMESPACE: Lazy<RClass> = Lazy::new(|ruby| {
    ruby.get_inner(&XML)
        .define_class("Namespace", ruby.class_object())
        .unwrap()
});

/// A copy of the prefix and URI. A document has one object for each pair
/// (ARCHITECTURE.md, departures).
#[derive(TypedData)]
#[magnus(class = "Lobzique::XML::Namespace", free_immediately)]
pub struct Namespace {
    prefix: Option<String>,
    href: String,
}

impl DataTypeFunctions for Namespace {}

impl Namespace {
    fn prefix(ruby: &Ruby, rb_self: &Self) -> Option<RString> {
        rb_self
            .prefix
            .as_ref()
            .map(|prefix| utf8_string(ruby, prefix))
    }

    fn href(ruby: &Ruby, rb_self: &Self) -> RString {
        utf8_string(ruby, &rb_self.href)
    }
}

pub fn wrap(
    ruby: &Ruby,
    document: Obj<Node>,
    prefix: Option<String>,
    href: String,
) -> Result<Value, Error> {
    let objects = document.namespaces(ruby)?;
    // Neither part has a zero byte.
    let key = match &prefix {
        Some(prefix) => format!("{prefix}\0{href}"),
        None => href.clone(),
    };
    let key = utf8_string(ruby, key);
    if let Some(namespace) = objects.get(key) {
        return Ok(namespace);
    }
    let namespace = ruby.obj_wrap_as(Namespace { prefix, href }, ruby.get_inner(&NAMESPACE));
    namespace.ivar_set("@document", document)?;
    objects.aset(key, namespace)?;
    Ok(namespace.as_value())
}

/// The prefix and URI of a `Namespace` that Ruby code gave.
pub fn unwrap(namespace: Value) -> Result<(Option<String>, String), Error> {
    let namespace = <&Namespace>::try_convert(namespace)?;
    Ok((namespace.prefix.clone(), namespace.href.clone()))
}

pub fn init(ruby: &Ruby) -> Result<(), Error> {
    let class = ruby.get_inner(&NAMESPACE);
    class.undef_default_alloc_func();
    class.define_method("prefix", method!(Namespace::prefix, 0))?;
    class.define_method("href", method!(Namespace::href, 0))?;
    Ok(())
}
