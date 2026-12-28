use super::node::{utf8_string, wrap, Node, NODE};
use super::{c14n, ELEMENT};
use crate::support::{c_string, call_initialize, displayed_class, obj_class, optional_arg};
use crate::XML;
use lobzique_core::dom::{self, CopyDepth, DocumentKind, NodeId, NodeType};
use magnus::{
    method, prelude::*, rb_sys::AsRawValue, typed_data::Obj, value::Lazy, Error, RClass, RString,
    Ruby, Value,
};

pub static DOCUMENT: Lazy<RClass> = Lazy::new(|ruby| {
    ruby.get_inner(&XML)
        .define_class("Document", ruby.get_inner(&NODE))
        .unwrap()
});

/// A document object of `class` that owns `arena`, before `initialize` has run:
/// `noko_xml_document_wrap` of Nokogiri.
pub fn wrap_document(ruby: &Ruby, class: RClass, arena: dom::Document) -> Result<Value, Error> {
    let document = ruby.obj_wrap_as(Node::new_document(arena), class);
    Node::complete_document(ruby, document);
    document.ivar_set("@decorators", ruby.qnil())?;
    document.ivar_set("@errors", ruby.qnil())?;
    Ok(document.as_value())
}

/// `Document.new(version = "1.0", *rest)`.
fn new(ruby: &Ruby, class: RClass, args: &[Value]) -> Result<Value, Error> {
    let version = optional_arg(ruby, args, 0);
    let version = if version.is_nil() {
        b"1.0".to_vec()
    } else {
        c_string(version)?
    };
    let mut arena = dom::Document::new(DocumentKind::Xml);
    arena.set_version(Some(version));
    let document = wrap_document(ruby, class, arena)?;
    call_initialize(document, args)?;
    Ok(document)
}

/// A document object that Ruby code gave. Raises as `noko_xml_document_unwrap`
/// does. Nodes keep their document in this form, so only arguments need
/// the check.
pub fn unwrap(ruby: &Ruby, document: Value) -> Result<Obj<Node>, Error> {
    let class = ruby.get_inner(&DOCUMENT);
    if !document.is_kind_of(class) {
        let message = format!(
            "wrong argument type {} (expected {})",
            displayed_class(document),
            class.inspect()
        );
        return Err(Error::new(ruby.exception_type_error(), message));
    }
    Obj::try_convert(document)
}

/// Runs `f` on the arena of the document. The borrow ends when `f` returns.
///
/// `f` must be `Send`. Ruby handles are not `Send`, so `f` can neither call
/// Ruby nor return a Ruby object (docs/architecture.md, "Memory model"). Copy
/// in beforehand what `f` needs from Ruby. Copy out what Ruby needs
/// from the arena.
pub fn with_arena<R: Send>(
    ruby: &Ruby,
    document: Obj<Node>,
    f: impl FnOnce(&dom::Document) -> R + Send,
) -> Result<R, Error> {
    let arena = document.arena(ruby)?;
    let arena = arena.try_borrow().map_err(|_| busy(ruby))?;
    Ok(f(&arena))
}

/// [`with_arena`] with a mutable borrow.
pub fn with_arena_mut<R: Send>(
    ruby: &Ruby,
    document: Obj<Node>,
    f: impl FnOnce(&mut dom::Document) -> R + Send,
) -> Result<R, Error> {
    let arena = document.arena(ruby)?;
    let mut arena = arena.try_borrow_mut().map_err(|_| busy(ruby))?;
    Ok(f(&mut arena))
}

/// [`with_arena_mut`] on two different documents at once.
pub fn with_arenas_mut<R: Send>(
    ruby: &Ruby,
    first: Obj<Node>,
    second: Obj<Node>,
    f: impl FnOnce(&mut dom::Document, &mut dom::Document) -> R + Send,
) -> Result<R, Error> {
    let (first, second) = (first.arena(ruby)?, second.arena(ruby)?);
    let mut first = first.try_borrow_mut().map_err(|_| busy(ruby))?;
    let mut second = second.try_borrow_mut().map_err(|_| busy(ruby))?;
    Ok(f(&mut first, &mut second))
}

// Unreachable while no borrow outlives a call into Ruby. A guard,
// not a feature.
fn busy(ruby: &Ruby) -> Error {
    Error::new(
        ruby.exception_runtime_error(),
        "document is in use by a native call",
    )
}

fn root(ruby: &Ruby, rb_self: Obj<Node>) -> Result<Option<Value>, Error> {
    let root = with_arena(ruby, rb_self, |arena| {
        arena.element_children(NodeId::DOCUMENT).next()
    })?;
    root.map(|id| wrap(ruby, rb_self, id)).transpose()
}

/// `Document#root=`. A root from another document is copied. The argument
/// is returned as given, still in its own document.
fn set_root(ruby: &Ruby, rb_self: Obj<Node>, new_root: Value) -> Result<Value, Error> {
    if new_root.is_nil() {
        with_arena_mut(ruby, rb_self, |arena| arena.set_root(None))?
            .expect("no root is always allowed");
        return Ok(new_root);
    }
    let node_class = ruby.get_inner(&NODE);
    if !new_root.is_kind_of(node_class) {
        let message = format!(
            "expected {} but received {}",
            node_class.inspect(),
            obj_class(new_root).inspect()
        );
        return Err(Error::new(ruby.exception_arg_error(), message));
    }
    let root = <&Node>::try_convert(new_root)?;
    let (root_document, id) = (root.document(ruby)?, root.id(ruby)?);
    if root.with_arena(ruby, |arena, id| arena.node_type(id))? != NodeType::Element {
        let message = format!("root must be a {}", ruby.get_inner(&ELEMENT).inspect());
        return Err(Error::new(ruby.exception_type_error(), message));
    }
    let set = if root_document.as_raw() == rb_self.as_raw() {
        with_arena_mut(ruby, rb_self, |arena| arena.set_root(Some(id)))?
    } else {
        with_arenas_mut(ruby, rb_self, root_document, |arena, source| {
            let copy = arena.import(source, id, CopyDepth::Deep);
            arena.set_root(copy)
        })?
    };
    set.expect("checked to be an element");
    Ok(new_root)
}

/// `Document#initialize_copy_with_args(other, level)`, after `Object#dup` has
/// allocated the copy and copied the instance variables. The arena is copied,
/// as `xmlCopyDoc` copies the document, with a new node cache.
fn initialize_copy_with_args(
    ruby: &Ruby,
    rb_self: Obj<Node>,
    other: Value,
    level: i32,
) -> Result<Value, Error> {
    let other = unwrap(ruby, other)?;
    let copy = with_arena(ruby, other, move |arena| arena.copy_document(level != 0))?;
    if !rb_self.adopt_arena(copy) {
        return Err(Error::new(
            ruby.exception_runtime_error(),
            "document is already initialized",
        ));
    }
    Node::complete_document(ruby, rb_self);
    Ok(rb_self.as_value())
}

fn encoding(ruby: &Ruby, rb_self: Obj<Node>) -> Result<Option<RString>, Error> {
    let encoding = with_arena(ruby, rb_self, |arena| arena.encoding().map(<[u8]>::to_vec))?;
    Ok(encoding.map(|encoding| utf8_string(ruby, encoding)))
}

fn set_encoding(ruby: &Ruby, rb_self: Obj<Node>, encoding: Value) -> Result<Value, Error> {
    let label = c_string(encoding)?;
    with_arena_mut(ruby, rb_self, |arena| arena.set_encoding(Some(label)))?;
    Ok(encoding)
}

fn version(ruby: &Ruby, rb_self: Obj<Node>) -> Result<Option<RString>, Error> {
    let version = with_arena(ruby, rb_self, |arena| arena.version().map(<[u8]>::to_vec))?;
    Ok(version.map(|version| utf8_string(ruby, version)))
}

fn remove_namespaces(ruby: &Ruby, rb_self: Obj<Node>) -> Result<Obj<Node>, Error> {
    with_arena_mut(ruby, rb_self, dom::Document::remove_namespaces)?;
    Ok(rb_self)
}

pub fn init(ruby: &Ruby) -> Result<(), Error> {
    let class = ruby.get_inner(&DOCUMENT);
    class.define_singleton_method("new", method!(new, -1))?;
    class.define_method("root", method!(root, 0))?;
    class.define_method("root=", method!(set_root, 1))?;
    class.define_method("encoding", method!(encoding, 0))?;
    class.define_method("encoding=", method!(set_encoding, 1))?;
    class.define_method("canonicalize", method!(c14n::canonicalize, -1))?;
    class.define_method("remove_namespaces!", method!(remove_namespaces, 0))?;
    class.define_method("version", method!(version, 0))?;
    class.define_protected_method(
        "initialize_copy_with_args",
        method!(initialize_copy_with_args, 2),
    )?;
    Ok(())
}
