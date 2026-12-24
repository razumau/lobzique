#![no_main]

//! The canonical form of a well-formed document must be well-formed and its own
//! canonical form. A subtree must give the same as the node set of its
//! nodes, which is computed without the shortcuts for whole trees. The first
//! byte has the options, the second picks the subtree.

use libfuzzer_sys::fuzz_target;
use lobzique_core::dom::{Document, NodeId};
use lobzique_core::xml::{
    canonicalize, namespace_axis, parse_document, C14nMode, C14nOptions, C14nSubset, Input,
    NodeSubset, ParseOptions,
};
use std::collections::HashSet;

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
    assert_same(&write(document, C14nSubset::Nodes(&node_set), &options), &canonical);
    if let Some(&root) = all.get(usize::from(*pick) * all.len() / 256) {
        assert_same(
            &write(document, C14nSubset::Nodes(&subset(document, root)), &options),
            &write(document, C14nSubset::Tree(root), &options),
        );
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
