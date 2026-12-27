//! Nokogiri's `reparent_node_with` over libxml2 2.13: which nodes can go
//! where, the copies of text and of nodes from other documents, text merging,
//! and the namespace fixes afterwards (`relink_namespace`).

use super::namespace::split_qualified_name;
use super::{CopyDepth, Document, NamespaceDefinition, NodeId, NodeKind, NodeType, QualName};
use html5ever::LocalName;
use std::{fmt, iter, mem};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    /// `add_child_node`, through `xmlAddChild`.
    LastChild,
    /// `add_previous_sibling_node`, through `xmlAddPrevSibling`.
    Before,
    /// `add_next_sibling_node`, through `xmlAddNextSibling`.
    After,
    /// `replace_node`, through `xmlReplaceNode`.
    Replace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReparentError {
    /// The DOM check of Nokogiri refuses this kind of node under this parent.
    NotAllowed,
    /// libxml2 refuses to put a node into or next to itself, or next to a node
    /// with no parent or an attribute. Nokogiri raises after it unlinks
    /// the node. Here nothing has changed.
    Refused,
    /// The node would become its own ancestor. Nokogiri raises after libxml2
    /// has linked the cycle. Here nothing has changed.
    Cycle,
}

impl fmt::Display for ReparentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ReparentError::NotAllowed => "node can't go there",
            ReparentError::Refused => "could not reparent node",
            ReparentError::Cycle => "node would become its own ancestor",
        })
    }
}

impl std::error::Error for ReparentError {}

impl Document {
    /// Moves a node of this document relative to `pivot`. Returns what is now
    /// in the tree for it: the node, its copy if it is text, or the text node
    /// that the copy merged into.
    pub fn reparent(
        &mut self,
        pivot: NodeId,
        position: Position,
        node: NodeId,
        namespace_inheritance: bool,
    ) -> Result<NodeId, ReparentError> {
        self.reparent_with(pivot, position, None, node, namespace_inheritance)
    }

    /// [`Document::reparent`] for a node of another document. It is copied
    /// into this one and unlinked from its own.
    pub fn reparent_from(
        &mut self,
        pivot: NodeId,
        position: Position,
        source: &mut Document,
        node: NodeId,
        namespace_inheritance: bool,
    ) -> Result<NodeId, ReparentError> {
        self.reparent_with(pivot, position, Some(source), node, namespace_inheritance)
    }

    fn reparent_with(
        &mut self,
        pivot: NodeId,
        position: Position,
        source: Option<&mut Document>,
        node: NodeId,
        namespace_inheritance: bool,
    ) -> Result<NodeId, ReparentError> {
        let parent = match position {
            Position::LastChild => Some(pivot),
            _ => self.parent(pivot),
        };
        let node_type = source.as_deref().unwrap_or(self).node_type(node);
        let is_self = source.is_none() && pivot == node;
        if let Some(parent) = parent {
            if !may_contain(self.node_type(parent), node_type) {
                return Err(ReparentError::NotAllowed);
            }
        }

        let is_text = node_type == NodeType::Text;
        let beside_itself =
            is_self && is_text && matches!(position, Position::Before | Position::After);
        // An attribute has an element but no siblings.
        let no_siblings = parent.is_none() || self.node_type(pivot) == NodeType::Attribute;
        if (is_self || (position != Position::LastChild && no_siblings)) && !beside_itself {
            return Err(ReparentError::Refused);
        }
        let inserted = if source.is_some() || is_text {
            let copy = match source.as_deref() {
                Some(source) => self.import(source, node, CopyDepth::Deep),
                None => self.copy(node, CopyDepth::Deep),
            };
            copy.ok_or(ReparentError::Refused)?
        } else {
            if parent
                .is_some_and(|parent| parent == node || self.ancestors(parent).any(|a| a == node))
            {
                return Err(ReparentError::Cycle);
            }
            node
        };
        match source {
            Some(source) => source.detach(node),
            None => self.detach(node),
        }
        if beside_itself {
            // Text next to itself: Nokogiri links the copy beside the unlinked
            // original, outside any tree. Siblings need a parent here,
            // so the copy stays detached.
            return Ok(inserted);
        }

        let reparented = match position {
            Position::LastChild => self.append_merging_text(pivot, inserted),
            Position::Before => self.insert_before(pivot, inserted).map(|()| inserted),
            Position::After => self.insert_after(pivot, inserted).map(|()| inserted),
            Position::Replace => self.replace_merging_text(pivot, inserted),
        }
        .expect("the checks above cover the tree's");
        self.relink_namespaces(reparented, namespace_inheritance);
        Ok(reparented)
    }

    /// `xmlAddChild`: text added after a text node goes into that node.
    fn append_merging_text(
        &mut self,
        parent: NodeId,
        node: NodeId,
    ) -> Result<NodeId, super::HierarchyError> {
        if let Some(last) = self.last_child(parent) {
            if self.merge_text(last, node) {
                return Ok(last);
            }
        }
        self.append_child(parent, node)?;
        Ok(node)
    }

    /// `xmlReplaceNode`, then the merge of Nokogiri for a text replacement
    /// with the text on each side. The text after it is first replaced
    /// by a copy. The original can have an object, so it must not be merged
    /// away.
    fn replace_merging_text(
        &mut self,
        pivot: NodeId,
        node: NodeId,
    ) -> Result<NodeId, super::HierarchyError> {
        let is_text = |document: &Document, id| matches!(document.node_kind(id), NodeKind::Text(_));
        if is_text(self, node) {
            if let Some(next) = self.next_sibling(pivot).filter(|&next| is_text(self, next)) {
                let copy = self
                    .copy(next, CopyDepth::Deep)
                    .expect("text can be copied");
                self.insert_before(next, copy)?;
                self.detach(next);
            }
        }
        self.insert_after(pivot, node)?;
        self.detach(pivot);
        if !is_text(self, node) {
            return Ok(node);
        }
        let mut merged = node;
        if let Some(previous) = self.previous_sibling(node) {
            if self.merge_text(previous, node) {
                self.detach(node);
                merged = previous;
            }
        }
        if let Some(next) = self.next_sibling(merged) {
            if self.merge_text(merged, next) {
                self.detach(next);
            }
        }
        Ok(merged)
    }

    /// Moves the text of `second` to the end of `first` if both are text nodes.
    /// `second` is always a copy that nothing refers to. libxml2 frees it. Here
    /// it stays as an empty slot.
    fn merge_text(&mut self, first: NodeId, second: NodeId) -> bool {
        if !matches!(self.node_kind(first), NodeKind::Text(_)) {
            return false;
        }
        let NodeKind::Text(text) = &mut self.node_mut(second).kind else {
            return false;
        };
        let text = mem::take(text);
        if let NodeKind::Text(first) = &mut self.node_mut(first).kind {
            first.extend_from_slice(&text);
        }
        true
    }

    fn relink_namespaces(&mut self, id: NodeId, namespace_inheritance: bool) {
        let mut pending = vec![id];
        while let Some(node) = pending.pop() {
            let is_element = match self.node_kind(node) {
                NodeKind::Element(_) => true,
                NodeKind::Attribute(_) => false,
                _ => continue,
            };
            let in_undeclared_default = self.resolve_prefix(node, is_element);
            let Some(parent) = self.parent(node).filter(|_| is_element) else {
                continue;
            };
            if namespace_inheritance
                && !in_undeclared_default
                && self.namespace(node).is_none()
                && self.namespace(parent).is_some()
            {
                if let NodeKind::Element(parent) = self.node_kind(parent) {
                    let (prefix, ns) = (parent.name.prefix.clone(), parent.name.ns.clone());
                    let local = self
                        .local_name(node)
                        .expect("an element has a name")
                        .clone();
                    self.rename(node, QualName::new(prefix, ns, local));
                }
            }
            self.drop_definitions_in_scope(node, parent);
            if in_undeclared_default || self.namespace(node).is_some() {
                pending.extend_from_slice(self.attributes(node));
                pending.extend(self.children(node));
            }
        }
    }

    /// A name written `prefix:local`, with no namespace or the default one,
    /// takes the namespace that the prefix now refers to. An element without
    /// a prefix takes the default namespace in scope, if there is one.
    /// Attributes with `xmlns` stay as they are. `true` for an element without
    /// a prefix where `xmlns=""` applies. libxml2 has a namespace for that,
    /// so the element doesn't inherit one.
    fn resolve_prefix(&mut self, id: NodeId, is_element: bool) -> bool {
        if self
            .namespace(id)
            .is_some_and(|namespace| namespace.prefix.is_some())
        {
            return false;
        }
        let Some(name) = self.local_name(id) else {
            return false;
        };
        let (prefix, local) = match split_qualified_name(name) {
            Some((prefix, local)) => (Some(prefix), local),
            None => (None, &**name),
        };
        if !is_element && matches!(prefix, None | Some("xmlns")) {
            return false;
        }
        let Some(namespace) = self.search_namespace(id, prefix.map(str::as_bytes)) else {
            return false;
        };
        if prefix.is_none() && namespace.href.is_empty() {
            return true;
        }
        let name = self.qualified_name(is_element, namespace.into(), LocalName::from(local));
        self.rename(id, name);
        false
    }

    /// Definitions that the new parent already has in scope with the same
    /// prefix are dropped.
    fn drop_definitions_in_scope(&mut self, id: NodeId, parent: NodeId) {
        if !self.defines_namespaces(id) {
            return;
        }
        let defining: Vec<NodeId> = iter::once(parent)
            .chain(self.ancestors(parent))
            .filter(|&node| self.defines_namespaces(node))
            .collect();
        let is_in_scope = |definition: &NamespaceDefinition| {
            let prefix = definition.prefix.as_deref().map(str::as_bytes);
            defining
                .iter()
                .find_map(|&node| self.definition_of(node, prefix))
                .is_some_and(|nearest| nearest.href == definition.href)
        };
        let NodeKind::Element(element) = self.node_kind(id) else {
            return;
        };
        let mut definitions = element.namespace_definitions.clone();
        definitions.retain(|definition| !is_in_scope(definition));
        if let NodeKind::Element(element) = &mut self.node_mut(id).kind {
            element.namespace_definitions = definitions;
        }
    }
}

/// Nokogiri's check of the hierarchy rules of the DOM, with its additions: text
/// can go directly into a document. Attributes take no children here,
/// because their values are bytes.
fn may_contain(parent: NodeType, child: NodeType) -> bool {
    use NodeType::*;
    let content = matches!(
        child,
        Element | ProcessingInstruction | Comment | Text | CDataSection | EntityReference
    );
    match parent {
        Document | HtmlDocument | DocumentFragment | Element => content,
        _ => false,
    }
}
