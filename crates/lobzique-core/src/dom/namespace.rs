//! Namespaces as libxml2 records them for Nokogiri. An element or attribute
//! is in at most one namespace. Elements carry the definitions that bring
//! prefixes into scope (libxml2's `nsDef`).

use super::{Document, DocumentKind, NodeId, NodeKind, QualName};
use html5ever::{ns, Namespace, Prefix};
use std::iter;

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

/// `prefix:local` split at the first colon, as libxml2's `xmlSplitQName2`
/// splits it. `None` when either side would be empty.
pub(super) fn split_qualified_name(name: &str) -> Option<(&str, &str)> {
    name.split_once(':')
        .filter(|(prefix, local)| !prefix.is_empty() && !local.is_empty())
}

const XML: NamespaceRef<'static> = NamespaceRef {
    prefix: Some("xml"),
    href: "http://www.w3.org/XML/1998/namespace",
};

impl Document {
    /// The namespace of the node as Nokogiri shows it. In an HTML document that
    /// is none for HTML elements, and the prefix that gumbo gives each foreign
    /// namespace. In an XML document it is the one the name was written with.
    pub fn namespace(&self, id: NodeId) -> Option<NamespaceRef<'_>> {
        let (name, prefixes): (_, &[(Namespace, &str)]) = match self.node_kind(id) {
            NodeKind::Element(element) => {
                (&element.name, &[(ns!(svg), "svg"), (ns!(mathml), "math")])
            }
            NodeKind::Attribute(attribute) => (
                &attribute.name,
                &[
                    (ns!(xlink), "xlink"),
                    (ns!(xml), "xml"),
                    (ns!(xmlns), "xmlns"),
                ],
            ),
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
        let prefix = prefixes
            .iter()
            .find(|(namespace, _)| *namespace == name.ns)
            .map(|&(_, prefix)| prefix)
            .or(name.prefix.as_deref());
        Some(NamespaceRef {
            prefix,
            href: &name.ns,
        })
    }

    pub fn namespace_definitions(&self, id: NodeId) -> &[NamespaceDefinition] {
        match self.node_kind(id) {
            NodeKind::Element(element) => &element.namespace_definitions,
            _ => &[],
        }
    }

    /// Defines a namespace on an element, unless its prefix already has a
    /// definition there, as libxml2's `xmlNewNs` does. Other nodes take none.
    pub fn define_namespace(&mut self, element: NodeId, prefix: Option<Prefix>, href: Namespace) {
        if let NodeKind::Element(element) = &mut self.node_mut(element).kind {
            let definitions = &mut element.namespace_definitions;
            if definitions.iter().all(|defined| defined.prefix != prefix) {
                definitions.push(NamespaceDefinition { prefix, href });
            }
        }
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
        let mut scopes: Vec<NamespaceRef<'_>> = Vec::new();
        for node in iter::once(id).chain(self.ancestors(id)) {
            for definition in self.namespace_definitions(node) {
                let definition = NamespaceRef::from(definition);
                if scopes.iter().all(|scope| scope.prefix != definition.prefix) {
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
        let has_prefix =
            |namespace: &NamespaceRef<'_>| namespace.prefix.map(str::as_bytes) == prefix;
        for node in iter::once(id).chain(self.ancestors(id)) {
            let defined = self
                .namespace_definitions(node)
                .iter()
                .map(NamespaceRef::from)
                .find(has_prefix);
            if defined.is_some() {
                return defined;
            }
            if node != id && matches!(self.node_kind(node), NodeKind::Element(_)) {
                if let Some(namespace) = self.namespace(node).filter(has_prefix) {
                    return Some(namespace);
                }
            }
        }
        None
    }
}
