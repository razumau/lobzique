//! `Document#canonicalize`, and what it shares with `Node#canonicalize`.

use super::document::with_arena;
use super::namespace;
use super::node::{utf8_string, wrap, Node};
use crate::support::{c_string, displayed_class};
use lobzique_core::dom::NodeId;
use lobzique_core::xml::{self, C14nMode, C14nOptions, C14nSubset, NodeSubset, RelativeNamespace};
use magnus::{
    prelude::*, scan_args::scan_args, typed_data::Obj, value::Fixnum, Error, RArray, RString, Ruby,
    Value,
};

/// `canonicalize(mode = nil, inclusive_namespaces = nil, with_comments = false)
/// { |node_or_namespace, parent| ... }`
pub fn canonicalize(ruby: &Ruby, rb_self: Obj<Node>, args: &[Value]) -> Result<RString, Error> {
    let args =
        scan_args::<(), (Option<Value>, Option<Value>, Option<Value>), (), (), (), ()>(args)?;
    let or_nil = |value: Option<Value>| value.unwrap_or_else(|| ruby.qnil().as_value());
    let (mode, inclusive_namespaces, with_comments) = args.optional;
    let options = options(
        ruby,
        or_nil(mode),
        or_nil(inclusive_namespaces),
        or_nil(with_comments),
    )?;
    let nodes = if ruby.block_given() {
        Some(ask_block(ruby, rb_self)?)
    } else {
        None
    };
    let canonical = with_arena(ruby, rb_self, move |arena| {
        let subset = nodes
            .as_ref()
            .map_or(C14nSubset::Document, C14nSubset::Nodes);
        xml::canonicalize(arena, subset, &options)
    })?;
    result(ruby, canonical)
}

/// Calls the block with every node of the document, attribute and namespace
/// in scope. The arena is released meanwhile, so the block can edit
/// the document. A node that it adds is not in the subset.
fn ask_block(ruby: &Ruby, document: Obj<Node>) -> Result<NodeSubset, Error> {
    let mut subset = NodeSubset::default();
    let nodes: Vec<NodeId> = with_arena(ruby, document, |arena| {
        arena.descendants(NodeId::DOCUMENT).collect()
    })?;
    for id in nodes {
        let parent = with_arena(ruby, document, |arena| arena.parent(id))?;
        let parent = parent
            .map(|parent| wrap(ruby, document, parent))
            .transpose()?;
        let node = wrap(ruby, document, id)?;
        if is_chosen(ruby, node, parent)? {
            subset.insert(id);
        }
        let (namespaces, attributes) = with_arena(ruby, document, |arena| {
            let namespaces: Vec<(Option<String>, String)> = xml::namespace_axis(arena, id)
                .iter()
                .map(|namespace| {
                    (
                        namespace.prefix.map(str::to_owned),
                        namespace.href.to_owned(),
                    )
                })
                .collect();
            (namespaces, arena.attributes(id).to_vec())
        })?;
        for (prefix, href) in namespaces {
            let namespace = namespace::wrap(ruby, document, prefix.clone(), href)?;
            if !is_chosen(ruby, namespace, Some(node))? {
                subset.hide_namespace(id, prefix.as_deref());
            }
        }
        for attribute in attributes {
            if is_chosen(ruby, wrap(ruby, document, attribute)?, Some(node))? {
                subset.insert(attribute);
            }
        }
    }
    Ok(subset)
}

fn is_chosen(ruby: &Ruby, object: Value, parent: Option<Value>) -> Result<bool, Error> {
    let answer: Value = ruby.yield_values((object, parent))?;
    Ok(answer.to_bool())
}

pub fn options(
    ruby: &Ruby,
    mode: Value,
    inclusive_namespaces: Value,
    with_comments: Value,
) -> Result<C14nOptions, Error> {
    let mode = if mode.is_nil() {
        C14nMode::Inclusive1_0
    } else {
        let number = Fixnum::from_value(mode).ok_or_else(|| wrong_type(ruby, mode, "Integer"))?;
        // The numbers of xmlC14NMode
        match number.to_i32()? {
            0 => C14nMode::Inclusive1_0,
            1 => C14nMode::Exclusive1_0,
            2 => C14nMode::Inclusive1_1,
            number => return Err(failed(ruby, &format!("unknown mode {number}"))),
        }
    };
    let mut inclusive_prefixes = Vec::new();
    if !inclusive_namespaces.is_nil() {
        let prefixes = RArray::from_value(inclusive_namespaces)
            .ok_or_else(|| wrong_type(ruby, inclusive_namespaces, "Array"))?;
        if mode != C14nMode::Exclusive1_0 {
            return Err(Error::new(
                ruby.exception_runtime_error(),
                "This canonicalizer does not support this operation",
            ));
        }
        for index in 0..prefixes.len() {
            // to_str of an entry can change the array.
            let prefix = c_string(prefixes.entry::<Value>(index as isize)?)?;
            // Names are UTF-8, so no other prefix is in the document.
            inclusive_prefixes.extend(String::from_utf8(prefix));
        }
    }
    Ok(C14nOptions {
        mode,
        inclusive_prefixes,
        with_comments: with_comments.to_bool(),
    })
}

pub fn result(
    ruby: &Ruby,
    canonical: Result<Vec<u8>, RelativeNamespace>,
) -> Result<RString, Error> {
    match canonical {
        Ok(canonical) => Ok(utf8_string(ruby, canonical)),
        Err(RelativeNamespace(uri)) => {
            Err(failed(ruby, &format!("relative namespace URI {uri:?}")))
        }
    }
}

fn failed(ruby: &Ruby, reason: &str) -> Error {
    Error::new(
        ruby.exception_runtime_error(),
        format!("canonicalization failed: {reason}"),
    )
}

fn wrong_type(ruby: &Ruby, value: Value, expected: &str) -> Error {
    let message = format!(
        "wrong argument type {} (expected {expected})",
        displayed_class(value)
    );
    Error::new(ruby.exception_type_error(), message)
}
