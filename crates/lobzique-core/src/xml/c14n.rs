//! Canonical XML 1.0 and 1.1, and Exclusive XML Canonicalization 1.0, for
//! `Document#canonicalize` of Nokogiri. Quotes are from the specifications.

use super::uri;
use crate::dom::{c_string, Document, NamespaceRef, NodeId, NodeKind};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;

const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";
const DEFAULT: &str = "";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum C14nMode {
    Inclusive1_0,
    Exclusive1_0,
    Inclusive1_1,
}

#[derive(Clone, Debug)]
pub struct C14nOptions {
    pub mode: C14nMode,
    /// The `InclusiveNamespaces PrefixList` of the exclusive mode. `#default`
    /// or an empty string stands for the default namespace.
    pub inclusive_prefixes: Vec<String>,
    pub with_comments: bool,
}

/// The nodes to write.
#[derive(Clone, Copy, Debug)]
pub enum C14nSubset<'a> {
    Document,
    /// A node with its descendants, and their attributes and namespaces. Nothing
    /// if the node is not in the document.
    Tree(NodeId),
    Nodes(&'a NodeSubset),
}

/// The document subset of the specification, a node set.
#[derive(Clone, Debug, Default)]
pub struct NodeSubset {
    nodes: HashSet<NodeId>,
    hidden_namespaces: HashMap<NodeId, HashSet<String>>,
}

impl NodeSubset {
    pub fn insert(&mut self, node: NodeId) {
        self.nodes.insert(node);
    }

    /// Takes a namespace out of the axis of an element. The others are
    /// in the subset.
    pub fn hide_namespace(&mut self, element: NodeId, prefix: Option<&str>) {
        self.hidden_namespaces
            .entry(element)
            .or_default()
            .insert(prefix.unwrap_or(DEFAULT).to_owned());
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum C14nError {
    /// "Implementations of XML canonicalization MUST report an operation failure
    /// on documents containing relative namespace URIs."
    RelativeNamespace(String),
    /// Canonical XML has the text of entities, and that of this one isn't there.
    EntityReference(String),
}

impl fmt::Display for C14nError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            C14nError::RelativeNamespace(uri) => write!(f, "relative namespace URI {uri:?}"),
            C14nError::EntityReference(name) => write!(f, "entity {name:?} is not loaded"),
        }
    }
}

impl std::error::Error for C14nError {}

/// The namespace nodes of an element in the data model of XPath, without
/// the one for `xml`, which is never written.
pub fn namespace_axis(document: &Document, element: NodeId) -> Vec<NamespaceRef<'_>> {
    let mut namespaces = document.namespace_scopes(element);
    namespaces.retain(|namespace| {
        namespace.prefix != Some("xml")
            && (namespace.prefix.is_some() || !namespace.href.is_empty())
    });
    namespaces
}

pub fn canonicalize(
    document: &Document,
    subset: C14nSubset<'_>,
    options: &C14nOptions,
) -> Result<Vec<u8>, C14nError> {
    check_namespaces(document)?;
    let mut writer = Writer {
        document,
        mode: options.mode,
        inclusive_prefixes: options
            .inclusive_prefixes
            .iter()
            .map(|prefix| match prefix.as_str() {
                "#default" => DEFAULT,
                prefix => prefix,
            })
            .collect(),
        with_comments: options.with_comments,
        subset,
        in_scope: Bindings::default(),
        rendered: Bindings::default(),
        after_document_element: false,
        out: Vec::new(),
        unloaded_entity: None,
    };
    match subset {
        C14nSubset::Document | C14nSubset::Nodes(_) => writer.document(),
        C14nSubset::Tree(NodeId::DOCUMENT) => writer.document(),
        C14nSubset::Tree(root) => {
            if document.ancestors(root).last() == Some(NodeId::DOCUMENT) {
                writer.subtree(root);
            }
        }
    }
    match writer.unloaded_entity {
        Some(name) => Err(C14nError::EntityReference(name)),
        None => Ok(writer.out),
    }
}

/// The whole document is checked, whatever the subset.
fn check_namespaces(document: &Document) -> Result<(), C14nError> {
    for id in document.descendants(NodeId::DOCUMENT) {
        for definition in document.namespace_definitions(id) {
            if !definition.href.is_empty() && !has_scheme(&definition.href) {
                return Err(C14nError::RelativeNamespace(definition.href.to_string()));
            }
        }
    }
    Ok(())
}

fn has_scheme(uri: &str) -> bool {
    uri.split_once(':').is_some_and(|(scheme, _)| {
        scheme.starts_with(|first: char| first.is_ascii_alphabetic())
            && scheme
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte))
    })
}

/// URIs by prefix. [`Bindings::restore`] undoes what an element changed.
#[derive(Default)]
struct Bindings<'a> {
    uris: BTreeMap<&'a str, &'a str>,
    undo: Vec<(&'a str, Option<&'a str>)>,
}

impl<'a> Bindings<'a> {
    fn get(&self, prefix: &str) -> Option<&'a str> {
        self.uris.get(prefix).copied()
    }

    fn set(&mut self, prefix: &'a str, uri: Option<&'a str>) {
        let previous = match uri {
            Some(uri) => self.uris.insert(prefix, uri),
            None => self.uris.remove(prefix),
        };
        if previous != uri {
            self.undo.push((prefix, previous));
        }
    }

    fn restore(&mut self, length: usize) {
        while self.undo.len() > length {
            match self.undo.pop() {
                Some((prefix, Some(uri))) => self.uris.insert(prefix, uri),
                Some((prefix, None)) => self.uris.remove(prefix),
                None => return,
            };
        }
    }
}

/// An open element, and how long the undo lists were before it.
struct Open {
    element: NodeId,
    is_visible: bool,
    in_scope: usize,
    rendered: usize,
}

struct AttributeToWrite<'a> {
    namespace: &'a str,
    prefix: Option<&'a str>,
    local: &'a str,
    value: Vec<u8>,
}

struct Writer<'a> {
    document: &'a Document,
    mode: C14nMode,
    inclusive_prefixes: BTreeSet<&'a str>,
    with_comments: bool,
    subset: C14nSubset<'a>,
    in_scope: Bindings<'a>,
    /// The namespaces that the nearest written ancestor has in the subset. For
    /// a prefix under the exclusive rules, the nearest one that visibly utilizes
    /// the prefix.
    rendered: Bindings<'a>,
    after_document_element: bool,
    out: Vec<u8>,
    unloaded_entity: Option<String>,
}

impl<'a> Writer<'a> {
    fn document(&mut self) {
        for child in self.document.children(NodeId::DOCUMENT) {
            self.node(child);
            if matches!(self.document.node_kind(child), NodeKind::Element(_)) {
                self.after_document_element = true;
            }
        }
    }

    fn subtree(&mut self, root: NodeId) {
        let document = self.document;
        if let NodeKind::Attribute(_) = document.node_kind(root) {
            let attribute = self.attribute_to_write(root);
            self.attribute(attribute);
            return;
        }
        if let Some(parent) = document.parent(root) {
            for namespace in namespace_axis(document, parent) {
                self.in_scope
                    .set(namespace.prefix.unwrap_or(DEFAULT), Some(namespace.href));
            }
            if parent == NodeId::DOCUMENT {
                self.after_document_element = document
                    .children(parent)
                    .take_while(|&child| child != root)
                    .any(|child| matches!(document.node_kind(child), NodeKind::Element(_)));
            }
        }
        self.node(root);
    }

    fn is_visible(&self, node: NodeId) -> bool {
        match self.subset {
            // Only nodes of the tree are asked about.
            C14nSubset::Document | C14nSubset::Tree(_) => true,
            C14nSubset::Nodes(subset) => subset.nodes.contains(&node),
        }
    }

    fn is_namespace_visible(&self, element: NodeId, prefix: &str) -> bool {
        match self.subset {
            C14nSubset::Document | C14nSubset::Tree(_) => true,
            C14nSubset::Nodes(subset) => !subset
                .hidden_namespaces
                .get(&element)
                .is_some_and(|hidden| hidden.contains(prefix)),
        }
    }

    /// Writes a node and its descendants, without recursion.
    fn node(&mut self, root: NodeId) {
        let document = self.document;
        let mut open: Vec<Open> = Vec::new();
        let mut current = root;
        loop {
            match document.node_kind(current) {
                NodeKind::Element(_) => {
                    let is_parent_visible = open.last().is_some_and(|parent| parent.is_visible);
                    let element = self.start_tag(current, is_parent_visible);
                    open.push(element);
                    if let Some(child) = document.first_child(current) {
                        current = child;
                        continue;
                    }
                    self.end_tag(open.pop());
                }
                NodeKind::Text(text) | NodeKind::CData(text) => {
                    if self.is_visible(current) {
                        self.escaped(c_string(text), text_reference);
                    }
                }
                NodeKind::Comment(text) => {
                    if self.with_comments && self.is_visible(current) {
                        self.outside_text(current, |writer| {
                            writer.out.extend_from_slice(b"<!--");
                            writer.escaped(c_string(text), markup_reference);
                            writer.out.extend_from_slice(b"-->");
                        });
                    }
                }
                NodeKind::ProcessingInstruction(pi) => {
                    if self.is_visible(current) {
                        self.outside_text(current, |writer| {
                            writer.out.extend_from_slice(b"<?");
                            writer.out.extend_from_slice(c_string(&pi.target));
                            let data = c_string(&pi.data);
                            if !data.is_empty() {
                                writer.out.push(b' ');
                                writer.escaped(data, markup_reference);
                            }
                            writer.out.extend_from_slice(b"?>");
                        });
                    }
                }
                NodeKind::EntityReference(name) if self.is_visible(current) => {
                    let name = String::from_utf8_lossy(name).into_owned();
                    self.unloaded_entity.get_or_insert(name);
                }
                NodeKind::Doctype(_)
                | NodeKind::EntityReference(_)
                | NodeKind::Attribute(_)
                | NodeKind::Document
                | NodeKind::DocumentFragment => {}
            }
            loop {
                if open.is_empty() {
                    return;
                }
                if let Some(next) = document.next_sibling(current) {
                    current = next;
                    break;
                }
                let element = open.pop();
                if let Some(element) = &element {
                    current = element.element;
                }
                self.end_tag(element);
            }
        }
    }

    /// A line feed separates comments and processing instructions outside
    /// the document element from it.
    fn outside_text(&mut self, node: NodeId, write: impl FnOnce(&mut Self)) {
        let is_outside = self.document.parent(node) == Some(NodeId::DOCUMENT);
        if is_outside && self.after_document_element {
            self.out.push(b'\n');
        }
        write(self);
        if is_outside && !self.after_document_element {
            self.out.push(b'\n');
        }
    }

    fn start_tag(&mut self, element: NodeId, is_parent_visible: bool) -> Open {
        let open = Open {
            element,
            is_visible: self.is_visible(element),
            in_scope: self.in_scope.undo.len(),
            rendered: self.rendered.undo.len(),
        };
        if open.is_visible {
            self.out.push(b'<');
            self.element_name(element);
        }
        for (prefix, uri) in self.namespaces_to_write(element, open.is_visible, is_parent_visible) {
            self.out.extend_from_slice(b" xmlns");
            if prefix != DEFAULT {
                self.out.push(b':');
                self.out.extend_from_slice(prefix.as_bytes());
            }
            self.out.extend_from_slice(b"=\"");
            self.escaped(uri.as_bytes(), attribute_reference);
            self.out.push(b'"');
        }
        for attribute in self.attributes_to_write(element, open.is_visible, is_parent_visible) {
            self.attribute(attribute);
        }
        if open.is_visible {
            self.out.push(b'>');
        }
        open
    }

    fn end_tag(&mut self, open: Option<Open>) {
        let Some(open) = open else { return };
        if open.is_visible {
            self.out.extend_from_slice(b"</");
            self.element_name(open.element);
            self.out.push(b'>');
        }
        self.in_scope.restore(open.in_scope);
        self.rendered.restore(open.rendered);
    }

    fn element_name(&mut self, id: NodeId) {
        if let NodeKind::Element(element) = self.document.node_kind(id) {
            let prefix = self.document.namespace(id).and_then(|ns| ns.prefix);
            self.qualified_name(prefix, &element.name.local);
        }
    }

    fn qualified_name(&mut self, prefix: Option<&str>, local: &str) {
        if let Some(prefix) = prefix.filter(|prefix| !prefix.is_empty()) {
            self.out.extend_from_slice(prefix.as_bytes());
            self.out.push(b':');
        }
        self.out.extend_from_slice(local.as_bytes());
    }

    fn namespaces_to_write(
        &mut self,
        element: NodeId,
        is_visible: bool,
        is_parent_visible: bool,
    ) -> BTreeMap<&'a str, &'a str> {
        let definitions = self.document.namespace_definitions(element);
        let mut own = BTreeSet::new();
        for definition in definitions {
            let namespace = NamespaceRef::from(definition);
            let prefix = namespace.prefix.unwrap_or(DEFAULT);
            if prefix == "xml" {
                continue;
            }
            let is_undeclared = prefix == DEFAULT && namespace.href.is_empty();
            self.in_scope
                .set(prefix, (!is_undeclared).then_some(namespace.href));
            own.insert(prefix);
        }

        let is_exclusive = self.mode == C14nMode::Exclusive1_0;
        let is_whole_tree = !matches!(self.subset, C14nSubset::Nodes(_));
        // The rest of the axis is that of the parent, which is written.
        let mut inclusive = if is_whole_tree && is_parent_visible {
            own
        } else {
            let mut prefixes: BTreeSet<&str> = self.in_scope.uris.keys().copied().collect();
            prefixes.insert(DEFAULT);
            crate::work::add(prefixes.len());
            prefixes
        };
        if is_exclusive {
            inclusive.retain(|prefix| self.inclusive_prefixes.contains(prefix));
        }

        let mut to_write = BTreeMap::new();
        for prefix in inclusive {
            let uri = self.in_scope.get(prefix);
            self.render(element, is_visible, prefix, uri, &mut to_write);
        }
        if is_exclusive && is_visible {
            for (prefix, uri) in self.visibly_utilized(element) {
                if !self.inclusive_prefixes.contains(prefix) {
                    self.render(element, is_visible, prefix, uri, &mut to_write);
                }
            }
        }
        to_write
    }

    /// Adds a namespace to those to write, unless the written ancestor
    /// in `rendered` has it already.
    fn render(
        &mut self,
        element: NodeId,
        is_visible: bool,
        prefix: &'a str,
        uri: Option<&'a str>,
        to_write: &mut BTreeMap<&'a str, &'a str>,
    ) {
        let uri = uri.filter(|_| self.is_namespace_visible(element, prefix));
        if uri == self.rendered.get(prefix) {
            return;
        }
        if let Some(uri) = uri {
            to_write.insert(prefix, uri);
        } else if prefix == DEFAULT && is_visible {
            to_write.insert(DEFAULT, "");
        }
        if is_visible {
            self.rendered.set(prefix, uri);
        }
    }

    /// The prefixes in the names of the element and of its attributes
    /// in the subset. The names have the URIs, so that nodes built without
    /// definitions get them too.
    fn visibly_utilized(&self, element: NodeId) -> BTreeMap<&'a str, Option<&'a str>> {
        let document = self.document;
        let mut utilized = BTreeMap::new();
        match document.namespace(element) {
            Some(NamespaceRef { prefix, href }) => {
                utilized.insert(prefix.unwrap_or(DEFAULT), Some(href))
            }
            None => utilized.insert(DEFAULT, self.in_scope.get(DEFAULT)),
        };
        for &attribute in document.attributes(element) {
            if let Some(NamespaceRef {
                prefix: Some(prefix),
                href,
            }) = document.namespace(attribute)
            {
                if self.is_visible(attribute) {
                    utilized.entry(prefix).or_insert(Some(href));
                }
            }
        }
        utilized.remove("xml");
        utilized
    }

    fn attributes_to_write(
        &self,
        element: NodeId,
        is_visible: bool,
        is_parent_visible: bool,
    ) -> Vec<AttributeToWrite<'a>> {
        let mut attributes: Vec<AttributeToWrite<'a>> = self
            .document
            .attributes(element)
            .iter()
            .filter(|&&id| self.is_visible(id) || (is_visible && self.is_always_written(id)))
            .map(|&attribute| self.attribute_to_write(attribute))
            .collect();
        if is_visible && !is_parent_visible {
            match self.mode {
                C14nMode::Inclusive1_0 => self.inherit(element, |_| true, &mut attributes),
                C14nMode::Inclusive1_1 => {
                    self.inherit(element, is_simple_inheritable, &mut attributes);
                    self.fix_up_base(element, &mut attributes);
                }
                C14nMode::Exclusive1_0 => {}
            }
        }
        attributes.sort_by_key(|attribute| (attribute.namespace, attribute.local));
        attributes
    }

    /// In Canonical XML 1.1, a written element keeps its own `xml:lang`, `xml:space`
    /// and `xml:base` if they are not in the subset. The text doesn't say so, but
    /// the W3C interop case xmlbase-c14n11spec3-103 and libxml2 do.
    fn is_always_written(&self, attribute: NodeId) -> bool {
        self.mode == C14nMode::Inclusive1_1
            && self
                .xml_attribute_name(attribute)
                .is_some_and(|name| name == "base" || is_simple_inheritable(name))
    }

    /// "All element nodes along E's ancestor axis are examined for nearest
    /// occurrences of attributes in the xml namespace (whether or not they are
    /// in the node-set). From this list of attributes, remove any that are
    /// in E's attribute axis (whether or not they are in the node-set)."
    fn inherit(
        &self,
        element: NodeId,
        is_inheritable: impl Fn(&str) -> bool,
        attributes: &mut Vec<AttributeToWrite<'a>>,
    ) {
        let mut seen: HashSet<&str> = self.xml_attributes(element).map(|(name, _)| name).collect();
        for ancestor in self.document.ancestors(element) {
            for (name, attribute) in self.xml_attributes(ancestor) {
                if is_inheritable(name) && seen.insert(name) {
                    attributes.push(self.attribute_to_write(attribute));
                }
            }
        }
    }

    /// The `xml:base` fixup of Canonical XML 1.1: the values of the omitted
    /// elements right above the element are joined with its own.
    fn fix_up_base(&self, element: NodeId, attributes: &mut Vec<AttributeToWrite<'a>>) {
        let base = |id: NodeId| {
            self.xml_attributes(id)
                .find(|&(name, _)| name == "base")
                .map(|(_, attribute)| self.attribute_to_write(attribute))
        };
        // In a subtree, all the ancestors of its root are omitted.
        let is_whole_tree = matches!(self.subset, C14nSubset::Tree(_));
        let mut omitted = self
            .document
            .ancestors(element)
            .take_while(|&ancestor| is_whole_tree || !self.is_visible(ancestor))
            .filter_map(base)
            .peekable();
        if omitted.peek().is_none() {
            return;
        }
        let mut fixed = base(element);
        for outer in omitted {
            fixed = Some(match fixed {
                Some(mut inner) => {
                    let reference = String::from_utf8_lossy(&inner.value);
                    let base = String::from_utf8_lossy(&outer.value);
                    crate::work::add(reference.len() + base.len());
                    inner.value = uri::join(&reference, &base).into_bytes();
                    inner
                }
                None => outer,
            });
        }
        attributes
            .retain(|attribute| (attribute.namespace, attribute.local) != (XML_NAMESPACE, "base"));
        attributes.extend(fixed.filter(|base| !base.value.is_empty()));
    }

    fn xml_attributes(&self, element: NodeId) -> impl Iterator<Item = (&'a str, NodeId)> + '_ {
        self.document
            .attributes(element)
            .iter()
            .filter_map(|&id| Some((self.xml_attribute_name(id)?, id)))
    }

    /// The local name of an attribute in the xml namespace
    fn xml_attribute_name(&self, id: NodeId) -> Option<&'a str> {
        match self.document.node_kind(id) {
            NodeKind::Attribute(attribute) if &*attribute.name.ns == XML_NAMESPACE => {
                Some(&*attribute.name.local)
            }
            _ => None,
        }
    }

    fn attribute_to_write(&self, id: NodeId) -> AttributeToWrite<'a> {
        let NodeKind::Attribute(attribute) = self.document.node_kind(id) else {
            unreachable!("only attributes are in the attribute list of an element");
        };
        let namespace = self.document.namespace(id);
        AttributeToWrite {
            namespace: namespace.map_or("", |namespace| namespace.href),
            prefix: namespace.and_then(|namespace| namespace.prefix),
            local: &attribute.name.local,
            value: c_string(&attribute.value).to_vec(),
        }
    }

    fn attribute(&mut self, attribute: AttributeToWrite<'a>) {
        self.out.push(b' ');
        self.qualified_name(attribute.prefix, attribute.local);
        self.out.extend_from_slice(b"=\"");
        self.escaped(&attribute.value, attribute_reference);
        self.out.push(b'"');
    }

    fn escaped(&mut self, text: &[u8], reference: fn(u8) -> Option<&'static [u8]>) {
        crate::work::add(text.len());
        let mut written = 0;
        for (index, &byte) in text.iter().enumerate() {
            if let Some(reference) = reference(byte) {
                self.out.extend_from_slice(&text[written..index]);
                self.out.extend_from_slice(reference);
                written = index + 1;
            }
        }
        self.out.extend_from_slice(&text[written..]);
    }
}

fn is_simple_inheritable(name: &str) -> bool {
    name == "lang" || name == "space"
}

fn text_reference(byte: u8) -> Option<&'static [u8]> {
    match byte {
        b'&' => Some(b"&amp;"),
        b'<' => Some(b"&lt;"),
        b'>' => Some(b"&gt;"),
        b'\r' => Some(b"&#xD;"),
        _ => None,
    }
}

fn attribute_reference(byte: u8) -> Option<&'static [u8]> {
    match byte {
        b'&' => Some(b"&amp;"),
        b'<' => Some(b"&lt;"),
        b'"' => Some(b"&quot;"),
        b'\t' => Some(b"&#x9;"),
        b'\n' => Some(b"&#xA;"),
        b'\r' => Some(b"&#xD;"),
        _ => None,
    }
}

/// For comments and processing instructions. The specification is silent on
/// the carriage return, which only an entity can bring there. libxml2 and Apache
/// Santuario write a reference.
fn markup_reference(byte: u8) -> Option<&'static [u8]> {
    (byte == b'\r').then_some(b"&#xD;")
}
