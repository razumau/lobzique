#![no_main]

//! Any bytes parsed as XPath must return a query or an error. Evaluating
//! a query must return a value or an error. Each node of a node set must appear
//! once, in document order. The input is the expression, a NUL, and markup
//! to search, which is parsed both as HTML and as XML. Custom calls get answers
//! of every type.
//!
//! Nested predicates cost the size of the document to the power of their depth,
//! as in libxml2. Expressions nested deeper than SHALLOW are evaluated only
//! on tiny documents, whose node count to that power stays within BUDGET.
//! A `following` or `preceding` step from many nodes costs about the square
//! of the size of the document. So do the string functions on the string value
//! of the document. The more steps and calls, the smaller the document.

use libfuzzer_sys::fuzz_target;
use lobzique_core::dom::{Document, NodeId, NodeKind};
use lobzique_core::html5::{self, Options};
use lobzique_core::xml::{self, Input, ParseOptions};
use lobzique_core::xpath::{evaluate, parse, Error, Outcome, Query, Value};
use std::borrow::Cow;
use std::collections::HashMap;

const SHALLOW: usize = 3;
const TINY: usize = 64;
const BUDGET: u64 = 1 << 20;

fuzz_target!(|data: &[u8]| {
    let (expression, markup) = match data.iter().position(|&b| b == 0) {
        Some(nul) => (&data[..nul], &data[nul + 1..]),
        None => (data, &b""[..]),
    };
    let Ok(query) = parse(expression) else {
        return;
    };
    let steps_and_calls = expression
        .iter()
        .filter(|&&b| matches!(b, b'/' | b'('))
        .count();
    let depth = nesting(expression);
    let max_len = if depth > SHALLOW { TINY } else { 4096 };
    if markup.len() > max_len || markup.len() * steps_and_calls > 8192 {
        return;
    }
    let options = Options {
        max_tree_depth: Some(400),
        max_attributes: Some(400),
        ..Options::default()
    };
    if let Ok((html, _)) = html5::parse_document(markup, &options) {
        search(&html, &query, depth);
    }
    let options = ParseOptions {
        recover: true,
        ..ParseOptions::default()
    };
    let xml = xml::parse_document(Input::utf8(markup.to_vec()), options).document;
    // Entities can make the document larger than the markup.
    if size(&xml) <= max_len {
        search(&xml, &query, depth);
    }
});

fn search(document: &Document, query: &Query, depth: usize) {
    if depth > SHALLOW && !within_budget(document, depth) {
        return;
    }
    let namespaces = HashMap::from([
        ("svg".to_string(), "http://www.w3.org/2000/svg".to_string()),
        ("p".to_string(), "v".to_string()),
    ]);
    let variables = HashMap::from([("v".to_string(), b"1".to_vec())]);
    let contexts = std::iter::once(NodeId::DOCUMENT)
        .chain(document.descendants(NodeId::DOCUMENT).step_by(7).take(4));
    for context in contexts {
        let mut answers = HashMap::new();
        for round in 0.. {
            let outcome =
                match evaluate(document, query, context, &namespaces, &variables, &answers) {
                    Ok(outcome) => outcome,
                    Err(_) => break,
                };
            match outcome {
                Outcome::Value(Value::NodeSet(nodes)) => {
                    check_order(document, &nodes);
                    break;
                }
                Outcome::Value(_) => break,
                Outcome::Calls(calls) => {
                    assert!(round < 10_000, "custom calls never settle");
                    for call in calls {
                        let answer = match (call.node.index() + call.site) % 5 {
                            0 => Ok(Value::Boolean(true)),
                            1 => Ok(Value::Number(1.0)),
                            2 => Ok(Value::String(Cow::Borrowed(b"x"))),
                            3 => Ok(Value::NodeSet(vec![call.node])),
                            _ => Err(Error::UnregisteredFunction),
                        };
                        answers.insert(call, answer);
                    }
                }
            }
        }
    }
}

/// The nodes and the bytes of their text
fn size(document: &Document) -> usize {
    document
        .node_ids()
        .map(|id| match document.node_kind(id) {
            NodeKind::Text(text) | NodeKind::CData(text) => 1 + text.len(),
            NodeKind::Attribute(attribute) => 1 + attribute.value.len(),
            _ => 1,
        })
        .sum()
}

fn nesting(expression: &[u8]) -> usize {
    let (mut depth, mut deepest) = (0usize, 0);
    for b in expression {
        match b {
            b'[' | b'(' => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b']' | b')' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

fn within_budget(document: &Document, depth: usize) -> bool {
    let nodes = document.node_ids().len() as u64;
    u32::try_from(depth)
        .ok()
        .and_then(|depth| nodes.checked_pow(depth))
        .is_some_and(|cost| cost <= BUDGET)
}

fn check_order(document: &Document, nodes: &[NodeId]) {
    for pair in nodes.windows(2) {
        let order = document.document_order(pair[0], pair[1]);
        assert_eq!(order, Some(std::cmp::Ordering::Less), "{pair:?}");
    }
}
