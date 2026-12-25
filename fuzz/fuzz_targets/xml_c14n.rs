#![no_main]

//! The canonical form of a well-formed document must be well-formed and its own
//! canonical form. A subtree must give the same as the node set of its
//! nodes, which is computed without the shortcuts for whole trees. A node set
//! with holes, as the XPath filters of signatures leave, must give what `Reference`
//! does. The first byte has the options, the second picks the subtree and the holes.

use libfuzzer_sys::fuzz_target;
use lobzique_core::dom::{Document, NodeId, NodeKind};
use lobzique_core::xml::{
    canonicalize, namespace_axis, parse_document, C14nMode, C14nOptions, C14nSubset, Input,
    NodeSubset, ParseOptions,
};
use std::collections::{BTreeMap, BTreeSet, HashSet};

const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";

/// A node set takes time for each namespace in scope of each element.
const NODE_SET_INPUT: usize = 4096;

fuzz_target!(|data: &[u8]| {
    let [flags, pick, input @ ..] = data else {
        return;
    };
    let options = C14nOptions {
        mode: match flags % 3 {
            0 => C14nMode::Inclusive1_0,
            1 => C14nMode::Exclusive1_0,
            _ => C14nMode::Inclusive1_1,
        },
        inclusive_prefixes: match flags >> 4 & 3 {
            0 => vec![],
            1 => vec!["#default".into()],
            2 => vec!["a".into(), "p".into()],
            _ => vec![String::new(), "b".into()],
        },
        with_comments: flags & 8 != 0,
    };
    let parsed = parse_document(Input::utf8(input.to_vec()), ParseOptions::default());
    let document = &parsed.document;
    let Ok(canonical) = canonicalize(document, C14nSubset::Document, &options) else {
        return;
    };
    if parsed.is_well_formed() {
        let again = parse_document(Input::utf8(canonical.clone()), ParseOptions::default());
        assert!(again.is_well_formed(), "{:?}", again.errors);
        let again = canonicalize(&again.document, C14nSubset::Document, &options);
        assert_same(&again.expect("the namespaces are the same"), &canonical);
    }

    if input.len() > NODE_SET_INPUT {
        return;
    }
    let all: Vec<NodeId> = document.descendants(NodeId::DOCUMENT).collect();
    let node_set = subset(document, NodeId::DOCUMENT);
    assert_same(
        &write(document, C14nSubset::Nodes(&node_set), &options),
        &canonical,
    );
    if let Some(&root) = all.get(usize::from(*pick) * all.len() / 256) {
        assert_same(
            &write(
                document,
                C14nSubset::Nodes(&subset(document, root)),
                &options,
            ),
            &write(document, C14nSubset::Tree(root), &options),
        );
    }

    // Canonical XML 1.1 differs only in what it does with these.
    let has_xml_attributes = input.windows(4).any(|window| window == b"xml:");
    if options.mode == C14nMode::Inclusive1_1 && has_xml_attributes {
        return;
    }
    let reference = Reference::new(document, &options, *pick);
    let written = canonicalize(document, C14nSubset::Nodes(&reference.subset()), &options);
    assert_eq!(written.is_err(), reference.has_unloaded_entity());
    if let Ok(written) = written {
        assert_same(&written, &reference.write());
    }
});

fn subset(document: &Document, root: NodeId) -> NodeSubset {
    let inside: HashSet<NodeId> = std::iter::once(root)
        .chain(document.descendants(root))
        .collect();
    let mut subset = NodeSubset::default();
    for node in document.descendants(NodeId::DOCUMENT) {
        if inside.contains(&node) {
            subset.insert(node);
            for &attribute in document.attributes(node) {
                subset.insert(attribute);
            }
        } else {
            for namespace in namespace_axis(document, node) {
                subset.hide_namespace(node, namespace.prefix);
            }
        }
    }
    subset
}

fn write(document: &Document, subset: C14nSubset<'_>, options: &C14nOptions) -> Vec<u8> {
    canonicalize(document, subset, options).expect("the namespaces were checked")
}

fn assert_same(actual: &[u8], expected: &[u8]) {
    assert_eq!(
        String::from_utf8_lossy(actual),
        String::from_utf8_lossy(expected)
    );
}

/// The canonical form of a node set by the text of the specifications, each node by
/// itself: Canonical XML 1.0, 2.3 and 2.4, and Exclusive XML Canonicalization, 3.
struct Reference<'a> {
    document: &'a Document,
    is_exclusive: bool,
    with_comments: bool,
    /// The default namespace is the empty prefix.
    inclusive_prefixes: BTreeSet<&'a str>,
    nodes: HashSet<NodeId>,
    /// The namespace nodes that are not in the set
    hidden: HashSet<(NodeId, &'a str)>,
}

/// By namespace and local name, the written name and value
type Attributes<'a> = BTreeMap<(&'a str, &'a str), (String, &'a [u8])>;

impl<'a> Reference<'a> {
    fn new(document: &'a Document, options: &'a C14nOptions, pick: u8) -> Reference<'a> {
        let mut state = u32::from(pick) + 1;
        // One in 2, 4, 8 or 16 is left out.
        let rarity = 2 << (pick & 3);
        let mut is_kept = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            !(state >> 16).is_multiple_of(rarity)
        };
        let mut nodes = HashSet::new();
        let mut hidden = HashSet::new();
        for node in document.descendants(NodeId::DOCUMENT) {
            nodes.extend(is_kept().then_some(node));
            for &attribute in document.attributes(node) {
                nodes.extend(is_kept().then_some(attribute));
            }
            for namespace in namespace_axis(document, node) {
                if !is_kept() {
                    hidden.insert((node, namespace.prefix.unwrap_or_default()));
                }
            }
        }
        let inclusive_prefixes = options.inclusive_prefixes.iter();
        Reference {
            document,
            is_exclusive: options.mode == C14nMode::Exclusive1_0,
            with_comments: options.with_comments,
            inclusive_prefixes: inclusive_prefixes
                .map(|prefix| prefix.strip_prefix("#default").unwrap_or(prefix))
                .collect(),
            nodes,
            hidden,
        }
    }

    fn subset(&self) -> NodeSubset {
        let mut subset = NodeSubset::default();
        for &node in &self.nodes {
            subset.insert(node);
        }
        for &(element, prefix) in &self.hidden {
            subset.hide_namespace(element, (!prefix.is_empty()).then_some(prefix));
        }
        subset
    }

    fn has_unloaded_entity(&self) -> bool {
        self.nodes
            .iter()
            .any(|&node| matches!(self.document.node_kind(node), NodeKind::EntityReference(_)))
    }

    fn write(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut is_after_root = false;
        for child in self.document.children(NodeId::DOCUMENT) {
            let is_root = matches!(self.document.node_kind(child), NodeKind::Element(_));
            let start = out.len();
            self.node(child, &mut out);
            if !is_root && out.len() > start {
                let at = if is_after_root { start } else { out.len() };
                out.insert(at, b'\n');
            }
            is_after_root |= is_root;
        }
        out
    }

    /// The depth of the tree is limited, so recursion is fine.
    fn node(&self, node: NodeId, out: &mut Vec<u8>) {
        let is_kept = self.nodes.contains(&node);
        match self.document.node_kind(node) {
            NodeKind::Element(_) => {
                let name = self.name(node);
                if is_kept {
                    out.extend(format!("<{name}").bytes());
                }
                for (prefix, uri) in self.namespaces(node) {
                    let colon = if prefix.is_empty() { "" } else { ":" };
                    out.extend(format!(" xmlns{colon}{prefix}=\"").bytes());
                    escape(uri.as_bytes(), b"&<\"\t\n\r", out);
                    out.push(b'"');
                }
                for (name, value) in self.attributes(node).into_values() {
                    out.extend(format!(" {name}=\"").bytes());
                    escape(value, b"&<\"\t\n\r", out);
                    out.push(b'"');
                }
                if is_kept {
                    out.push(b'>');
                }
                for child in self.document.children(node) {
                    self.node(child, out);
                }
                if is_kept {
                    out.extend(format!("</{name}>").bytes());
                }
            }
            NodeKind::Text(text) | NodeKind::CData(text) if is_kept => {
                escape(text, b"&<>\r", out);
            }
            NodeKind::Comment(text) if is_kept && self.with_comments => {
                out.extend(b"<!--");
                escape(text, b"\r", out);
                out.extend(b"-->");
            }
            NodeKind::ProcessingInstruction(instruction) if is_kept => {
                out.extend(b"<?");
                out.extend(&instruction.target);
                if !instruction.data.is_empty() {
                    out.push(b' ');
                    escape(&instruction.data, b"\r", out);
                }
                out.extend(b"?>");
            }
            _ => {}
        }
    }

    fn name(&self, node: NodeId) -> String {
        let local = match self.document.node_kind(node) {
            NodeKind::Element(element) => &element.name.local,
            NodeKind::Attribute(attribute) => &attribute.name.local,
            _ => unreachable!("other nodes have no qualified names"),
        };
        match self.document.namespace(node).and_then(|ns| ns.prefix) {
            Some(prefix) if !prefix.is_empty() => format!("{prefix}:{local}"),
            _ => local.to_string(),
        }
    }

    /// The namespace nodes to write: those in the set that "the nearest ancestor element
    /// that is in the node-set" doesn't have. Under the exclusive rules it is the nearest
    /// one that visibly utilizes the prefix too, and so does the element.
    fn namespaces(&self, element: NodeId) -> BTreeMap<&'a str, &'a str> {
        let is_kept = self.nodes.contains(&element);
        let mut prefixes: BTreeSet<&str> = namespace_axis(self.document, element)
            .iter()
            .map(|namespace| namespace.prefix.unwrap_or_default())
            .collect();
        prefixes.insert("");
        let mut found = BTreeMap::new();
        for prefix in prefixes {
            let is_exclusive = self.is_exclusive && !self.inclusive_prefixes.contains(prefix);
            if is_exclusive && !(is_kept && self.utilizes(element, prefix)) {
                continue;
            }
            let written = self
                .document
                .ancestors(element)
                .find(|&ancestor| {
                    self.nodes.contains(&ancestor)
                        && (!is_exclusive || self.utilizes(ancestor, prefix))
                })
                .and_then(|ancestor| self.namespace(ancestor, prefix));
            match self.namespace(element, prefix) {
                namespace if namespace == written => {}
                Some(uri) => _ = found.insert(prefix, uri),
                // `xmlns=""`, which only an element has
                None if prefix.is_empty() && is_kept => _ = found.insert("", ""),
                None => {}
            }
        }
        found
    }

    /// The namespace node of the element, if it is in the set
    fn namespace(&self, element: NodeId, prefix: &str) -> Option<&'a str> {
        namespace_axis(self.document, element)
            .into_iter()
            .find(|namespace| namespace.prefix.unwrap_or_default() == prefix)
            .filter(|_| !self.hidden.contains(&(element, prefix)))
            .map(|namespace| namespace.href)
    }

    fn utilizes(&self, element: NodeId, prefix: &str) -> bool {
        let prefix_of = |node| self.document.namespace(node).and_then(|ns| ns.prefix);
        prefix_of(element).unwrap_or_default() == prefix
            || self
                .document
                .attributes(element)
                .iter()
                .any(|&id| self.nodes.contains(&id) && prefix_of(id) == Some(prefix))
    }

    fn attributes(&self, element: NodeId) -> Attributes<'a> {
        let attributes_of = |element: NodeId| {
            self.document.attributes(element).iter().filter_map(|&id| {
                let NodeKind::Attribute(attribute) = self.document.node_kind(id) else {
                    return None;
                };
                let uri = self.document.namespace(id).map_or("", |ns| ns.href);
                let written = (self.name(id), &attribute.value[..]);
                Some((id, (uri, &*attribute.name.local), written))
            })
        };
        let mut found: Attributes<'a> = attributes_of(element)
            .filter(|(id, _, _)| self.nodes.contains(id))
            .map(|(_, name, written)| (name, written))
            .collect();
        let parent = self.document.parent(element);
        let is_orphan = parent.is_none_or(|parent| !self.nodes.contains(&parent));
        if self.nodes.contains(&element) && is_orphan && !self.is_exclusive {
            // "remove any that are in E's attribute axis (whether or not they are
            // in the node-set)"
            let mut seen: HashSet<_> = attributes_of(element).map(|(_, name, _)| name).collect();
            for ancestor in self.document.ancestors(element) {
                for (_, name, written) in attributes_of(ancestor) {
                    if name.0 == XML_NAMESPACE && seen.insert(name) {
                        found.insert(name, written);
                    }
                }
            }
        }
        found
    }
}

fn escape(text: &[u8], special: &[u8], out: &mut Vec<u8>) {
    for &byte in text {
        if !special.contains(&byte) {
            out.push(byte);
            continue;
        }
        out.extend(match byte {
            b'&' => &b"&amp;"[..],
            b'<' => b"&lt;",
            b'>' => b"&gt;",
            b'"' => b"&quot;",
            b'\t' => b"&#x9;",
            b'\n' => b"&#xA;",
            _ => b"&#xD;",
        });
    }
}
