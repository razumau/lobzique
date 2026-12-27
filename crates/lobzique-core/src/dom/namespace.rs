//! Namespaces as libxml2 records them for Nokogiri. An element or attribute
//! is in at most one namespace. Elements carry the definitions that bring
//! prefixes into scope (libxml2's `nsDef`).

use super::{Document, DocumentKind, NodeId, NodeKind, QualName};
use html5ever::{ns, LocalName, Namespace, Prefix};
use std::collections::{HashMap, HashSet};
use std::mem::size_of;
use std::ops::Deref;
use std::{iter, mem};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NamespaceRef<'a> {
    pub prefix: Option<&'a str>,
    pub href: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamespaceDefinition {
    pub prefix: Option<Prefix>,
    pub href: Namespace,
}

impl<'a> From<&'a NamespaceDefinition> for NamespaceRef<'a> {
    fn from(definition: &'a NamespaceDefinition) -> NamespaceRef<'a> {
        NamespaceRef {
            prefix: definition.prefix.as_deref(),
            href: &definition.href,
        }
    }
}

impl From<NamespaceRef<'_>> for NamespaceDefinition {
    fn from(namespace: NamespaceRef<'_>) -> NamespaceDefinition {
        NamespaceDefinition {
            prefix: namespace.prefix.map(Prefix::from),
            href: Namespace::from(namespace.href),
        }
    }
}

/// The definitions on one element, in the order they were made. A lookup does not
/// depend on how many there are.
#[derive(Clone, Debug, Default)]
pub struct NamespaceDefinitions {
    list: Vec<NamespaceDefinition>,
    /// Boxed because few elements have one.
    index: Option<Box<PrefixIndex>>,
}

/// Places in the list. Not keyed by `Prefix`, which would intern each prefix
/// that is looked up.
#[derive(Clone, Debug, Default)]
struct PrefixIndex {
    default: Option<usize>,
    prefixes: HashMap<Box<[u8]>, usize>,
}

impl NamespaceDefinitions {
    /// Up to this many are searched without an index.
    const UNINDEXED: usize = 8;

    pub(super) fn find(&self, prefix: Option<&[u8]>) -> Option<&NamespaceDefinition> {
        let Some(index) = &self.index else {
            crate::work::add(self.list.len());
            return self
                .list
                .iter()
                .find(|defined| defined.prefix.as_deref().map(str::as_bytes) == prefix);
        };
        crate::work::add(1);
        let place = match prefix {
            Some(prefix) => index.prefixes.get(prefix).copied(),
            None => index.default,
        };
        place.map(|place| &self.list[place])
    }

    /// Unless the prefix already has a definition
    fn define(&mut self, definition: NamespaceDefinition) {
        let prefix = definition.prefix.as_deref().map(str::as_bytes);
        if self.find(prefix).is_some() {
            return;
        }
        if let Some(index) = &mut self.index {
            index.add(prefix, self.list.len());
        }
        self.list.push(definition);
        if self.index.is_none() {
            self.reindex();
        }
    }

    pub(super) fn clear(&mut self) {
        *self = NamespaceDefinitions::default();
    }

    pub(super) fn retain(&mut self, keep: impl FnMut(&NamespaceDefinition) -> bool) {
        let mut list = mem::take(&mut self.list);
        list.retain(keep);
        *self = list.into();
    }

    fn reindex(&mut self) {
        self.index = (self.list.len() > Self::UNINDEXED).then(|| {
            crate::work::add(self.list.len());
            let mut index = Box::<PrefixIndex>::default();
            for (place, definition) in self.list.iter().enumerate() {
                index.add(definition.prefix.as_deref().map(str::as_bytes), place);
            }
            index
        });
    }

    pub(super) fn heap_size(&self) -> usize {
        let index = self.index.as_ref().map_or(0, |index| {
            size_of::<PrefixIndex>()
                + index.prefixes.capacity() * size_of::<(Box<[u8]>, usize)>()
                + index.prefixes.keys().map(|key| key.len()).sum::<usize>()
        });
        self.list.capacity() * size_of::<NamespaceDefinition>() + index
    }
}

impl PrefixIndex {
    /// The first definition of a prefix counts.
    fn add(&mut self, prefix: Option<&[u8]>, place: usize) {
        match prefix {
            Some(prefix) => _ = self.prefixes.entry(prefix.into()).or_insert(place),
            None => _ = self.default.get_or_insert(place),
        }
    }
}

impl From<Vec<NamespaceDefinition>> for NamespaceDefinitions {
    fn from(list: Vec<NamespaceDefinition>) -> NamespaceDefinitions {
        let mut definitions = NamespaceDefinitions { list, index: None };
        definitions.reindex();
        definitions
    }
}

impl Deref for NamespaceDefinitions {
    type Target = [NamespaceDefinition];

    fn deref(&self) -> &[NamespaceDefinition] {
        &self.list
    }
}

/// `prefix:local` split at the first colon, as libxml2's `xmlSplitQName2`
/// splits it. `None` when either side would be empty.
pub(super) fn split_qualified_name(name: &str) -> Option<(&str, &str)> {
    name.split_once(':')
        .filter(|(prefix, local)| !prefix.is_empty() && !local.is_empty())
}

/// The prefix that gumbo gives an element in a foreign namespace. The HTML
/// parser leaves it out of the name.
fn element_prefix(ns: &Namespace) -> Option<&'static str> {
    match *ns {
        ns!(svg) => Some("svg"),
        ns!(mathml) => Some("math"),
        _ => None,
    }
}

fn attribute_prefix(ns: &Namespace) -> Option<&'static str> {
    match *ns {
        ns!(xlink) => Some("xlink"),
        ns!(xml) => Some("xml"),
        ns!(xmlns) => Some("xmlns"),
        _ => None,
    }
}

const XML: NamespaceRef<'static> = NamespaceRef {
    prefix: Some("xml"),
    href: "http://www.w3.org/XML/1998/namespace",
};

/// In an HTML document, the prefix of an element that has none, in a namespace
/// where an element without one is shown with the prefix of gumbo.
const NO_PREFIX: &str = "";

impl Document {
    /// The namespace of the node as Nokogiri shows it. In an HTML document that
    /// is none for HTML elements, and the prefix that gumbo gives each foreign
    /// namespace. In an XML document it is the one the name was written with.
    pub fn namespace(&self, id: NodeId) -> Option<NamespaceRef<'_>> {
        let (name, is_element) = match self.node_kind(id) {
            NodeKind::Element(element) => (&element.name, true),
            NodeKind::Attribute(attribute) => (&attribute.name, false),
            _ => return None,
        };
        if name.ns == ns!() {
            return None;
        }
        if self.kind == DocumentKind::Xml {
            return Some(NamespaceRef {
                prefix: name.prefix.as_deref(),
                href: &name.ns,
            });
        }
        if name.ns == ns!(html) {
            return None;
        }
        let written = name.prefix.as_deref();
        let prefix = if is_element {
            match written {
                Some(NO_PREFIX) => None,
                Some(prefix) => Some(prefix),
                None => element_prefix(&name.ns),
            }
        } else {
            attribute_prefix(&name.ns).or(written)
        };
        Some(NamespaceRef {
            prefix,
            href: &name.ns,
        })
    }

    pub fn namespace_definitions(&self, id: NodeId) -> &[NamespaceDefinition] {
        match self.node_kind(id) {
            NodeKind::Element(element) => {
                crate::work::add(element.namespace_definitions.len());
                &element.namespace_definitions
            }
            _ => &[],
        }
    }

    pub(super) fn defines_namespaces(&self, id: NodeId) -> bool {
        matches!(self.node_kind(id), NodeKind::Element(element) if !element.namespace_definitions.is_empty())
    }

    /// The definition of the prefix on this very node.
    pub(super) fn definition_of(
        &self,
        id: NodeId,
        prefix: Option<&[u8]>,
    ) -> Option<&NamespaceDefinition> {
        match self.node_kind(id) {
            NodeKind::Element(element) => element.namespace_definitions.find(prefix),
            _ => None,
        }
    }

    /// Defines a namespace on an element, unless its prefix already has a
    /// definition there, as libxml2's `xmlNewNs` does. Other nodes take none.
    pub fn define_namespace(&mut self, element: NodeId, prefix: Option<Prefix>, href: Namespace) {
        if let NodeKind::Element(element) = &mut self.node_mut(element).kind {
            element
                .namespace_definitions
                .define(NamespaceDefinition { prefix, href });
        }
    }

    /// Nokogiri's `Node#add_namespace_definition`. A definition of the prefix
    /// that is in scope is returned as it is, whatever its href. The definition
    /// for a node that isn't an element goes on its parent. The node is put
    /// in the namespace if it isn't an element or there is no prefix.
    pub fn add_namespace_definition(
        &mut self,
        id: NodeId,
        prefix: Option<&str>,
        href: &str,
    ) -> Option<NamespaceDefinition> {
        let is_element = matches!(self.node_kind(id), NodeKind::Element(_));
        let in_scope = self
            .search_namespace(id, prefix.map(str::as_bytes))
            .map(NamespaceDefinition::from);
        let namespace = match in_scope {
            Some(namespace) => namespace,
            None => {
                let namespace = NamespaceDefinition::from(NamespaceRef { prefix, href });
                let element = if is_element {
                    Some(id)
                } else {
                    self.parent(id)
                };
                if let Some(element) = element {
                    if !matches!(self.node_kind(element), NodeKind::Element(_)) {
                        return None;
                    }
                    let NamespaceDefinition { prefix, href } = namespace.clone();
                    self.define_namespace(element, prefix, href);
                }
                namespace
            }
        };
        if prefix.is_none() || !is_element {
            self.put_in_namespace(id, namespace.clone());
        }
        Some(namespace)
    }

    /// Nokogiri's `Node#namespace=`. An element gets a definition
    /// of the namespace if nothing defines its prefix there.
    pub fn set_namespace(&mut self, id: NodeId, namespace: Option<NamespaceDefinition>) {
        let Some(namespace) = namespace else {
            let href = match self.node_kind(id) {
                NodeKind::Element(_) => self.default_namespace(),
                _ => ns!(),
            };
            self.put_in_namespace(id, NamespaceDefinition { prefix: None, href });
            return;
        };
        self.put_in_namespace(id, namespace.clone());
        let prefix = namespace.prefix.as_deref().map(str::as_bytes);
        if self.search_namespace(id, prefix).is_none() {
            self.define_namespace(id, namespace.prefix, namespace.href);
        }
    }

    /// Changes only the name of an element or attribute, as `xmlSetNs` does.
    fn put_in_namespace(&mut self, id: NodeId, namespace: NamespaceDefinition) {
        if let Some(local) = self.local_name(id).cloned() {
            let is_element = matches!(self.node_kind(id), NodeKind::Element(_));
            let name = self.qualified_name(is_element, namespace, local);
            self.rename(id, name);
        }
    }

    /// A name for this kind of document that [`Document::namespace`] shows
    /// with the prefix of `namespace`, or with none.
    pub(super) fn qualified_name(
        &self,
        is_element: bool,
        namespace: NamespaceDefinition,
        local: LocalName,
    ) -> QualName {
        let NamespaceDefinition { prefix, href } = namespace;
        if is_element && (href == ns!() || href == self.default_namespace()) {
            return QualName::new(None, self.default_namespace(), local);
        }
        if href == ns!() {
            return QualName::new(None, href, local);
        }
        let hides_implied = is_element
            && self.kind == DocumentKind::Html
            && prefix.is_none()
            && element_prefix(&href).is_some();
        let prefix = if hides_implied {
            Some(Prefix::from(NO_PREFIX))
        } else {
            prefix
        };
        QualName::new(prefix, href, local)
    }

    /// Nokogiri's `Document#remove_namespaces!`. Only nodes in the tree lose
    /// their namespaces.
    pub fn remove_namespaces(&mut self) {
        let elements: Vec<NodeId> = self.descendants(NodeId::DOCUMENT).collect();
        for id in elements {
            let default_namespace = self.default_namespace();
            let NodeKind::Element(element) = &mut self.node_mut(id).kind else {
                continue;
            };
            element.namespace_definitions.clear();
            let attributes = element.attributes.clone();
            let local = element.name.local.clone();
            element.name = QualName::new(None, default_namespace, local);
            for attribute in attributes {
                if let NodeKind::Attribute(attribute) = &mut self.node_mut(attribute).kind {
                    attribute.name.prefix = None;
                    attribute.name.ns = ns!();
                }
            }
        }
    }

    /// Every namespace in scope at the node, nearest definition first, one
    /// per prefix: libxml2's `xmlGetNsList`.
    pub fn namespace_scopes(&self, id: NodeId) -> Vec<NamespaceRef<'_>> {
        let mut scopes = Vec::new();
        let mut seen = HashSet::new();
        for node in iter::once(id).chain(self.ancestors(id)) {
            for definition in self.namespace_definitions(node) {
                let definition = NamespaceRef::from(definition);
                if seen.insert(definition.prefix) {
                    scopes.push(definition);
                }
            }
        }
        scopes
    }

    /// The namespace that `prefix`, or no prefix, refers to at the node:
    /// libxml2's `xmlSearchNs`. It also accepts the namespace of an ancestor element
    /// that has no definition in scope.
    pub fn search_namespace(&self, id: NodeId, prefix: Option<&[u8]>) -> Option<NamespaceRef<'_>> {
        if prefix == Some(b"xml") {
            return Some(XML);
        }
        for node in iter::once(id).chain(self.ancestors(id)) {
            if let Some(definition) = self.definition_of(node, prefix) {
                return Some(definition.into());
            }
            if node != id && matches!(self.node_kind(node), NodeKind::Element(_)) {
                let own = self
                    .namespace(node)
                    .filter(|namespace| namespace.prefix.map(str::as_bytes) == prefix);
                if own.is_some() {
                    return own;
                }
            }
        }
        None
    }
}
