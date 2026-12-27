#![no_main]

//! Catches superlinear work in the XML code, as html5_scaling does for HTML, but by
//! the share of the work that is superlinear (`curve`). A ratio of costs misses
//! quadratic work that is small next to the linear work with few copies.
//!
//! A few copies are cheap but show steps as curves: `p089` is defined only from the
//! 90th copy on. So they only screen, and many copies confirm. Both curves there
//! must be steep. They share no interval, so one step or change of slope, such as
//! where the depth reaches its limit, can't bend both.
//!
//! What is repeated is declarations, attributes of the root, and its content, all
//! three at once, so that the work for each pair of them shows. A `$` in them is the
//! number of the copy, so that names and values can be distinct.
//!
//! The first byte picks what is done with the document. The declarations are up to the
//! first line feed, the attributes up to the second, and the content is the rest.
//! Seeds are in fuzz/seeds/xml_scaling.
//!
//! With XML_SCALING_OPERATION set to 0 to 7, only inputs for that operation run.

use libfuzzer_sys::fuzz_target;
use lobzique_core::dom::{Document, NodeId, Position};
use lobzique_core::work;
use lobzique_core::xml::{
    canonicalize, namespaces_in_scope, parse_document, save_options::*, write, C14nMode,
    C14nOptions, C14nSubset, Decoder, FragmentParser, Input, ParseOptions, Reader, SaxEvent,
    SaxParser, Schema,
};
use std::sync::LazyLock;

const SCREEN: [usize; 3] = [24, 48, 96];
/// `repeat` numbers up to 1000 copies.
const CONFIRM: [usize; 5] = [120, 240, 480, 720, 960];
const MAX_UNIT: usize = 256;
const SCREEN_CURVE: f64 = 0.02;
/// The same quadratic work curves a third as much over the evenly spaced copies.
const CONFIRM_CURVES: [f64; 2] = [0.1, 0.1 / 3.0];

const SCHEMA: &str = include_str!("xml_scaling.xsd");

static ONLY_OPERATION: LazyLock<Option<u8>> = LazyLock::new(|| {
    let operation = std::env::var("XML_SCALING_OPERATION").ok()?;
    Some(operation.parse().expect("an operation is a number"))
});

thread_local! {
    static COMPILED: Schema = {
        let schema = parse(SCHEMA.as_bytes().to_vec(), false);
        Schema::new(&schema, None).expect("the schema is valid")
    };
}

struct Run {
    work: u64,
    depth: u64,
    size: u64,
}

fuzz_target!(|data: &[u8]| {
    let Some((&operation, unit)) = data.split_first() else {
        return;
    };
    if unit.is_empty() || unit.len() > MAX_UNIT {
        return;
    }
    // Not mapped to the operation, so that an artifact fails without the variable too
    if ONLY_OPERATION.is_some_and(|only| operation % 8 != only) {
        return;
    }
    COMPILED.with(|_| {});
    let mut parts = unit.splitn(3, |&byte| byte == b'\n');
    let mut part = || parts.next().unwrap_or_default();
    let parts = [part(), part(), part()];
    let run_copies = |copies| run(parts.map(|part| repeat(part, copies)), operation);
    if curve(&SCREEN.map(run_copies)) <= SCREEN_CURVE {
        return;
    }
    let runs = CONFIRM.map(run_copies);
    let curves = [curve(&runs[..3]), curve(&runs[2..])];
    assert!(
        curves
            .iter()
            .zip(CONFIRM_CURVES)
            .any(|(&curve, limit)| curve <= limit),
        "work for {CONFIRM:?} copies: {:?} (curves {curves:.2?}, depths {:?}, sizes {:?})",
        runs.each_ref().map(|run| run.work),
        runs.each_ref().map(|run| run.depth),
        runs.each_ref().map(|run| run.size),
    );
});

/// The share of the work of the last of three runs that is superlinear in the bytes
/// of input and output. Work can grow with the depth of the tree, so it must be
/// superlinear per level too. Per level alone, linear work curves where the depth
/// reaches its limit.
fn curve(runs: &[Run]) -> f64 {
    let total = curve_of(runs, |run| run.work as f64);
    let per_level = curve_of(runs, |run| run.work as f64 / (run.depth + 1) as f64);
    total.min(per_level)
}

fn curve_of(runs: &[Run], work: fn(&Run) -> f64) -> f64 {
    let [a, b, c] = runs else {
        unreachable!("a curve takes three runs")
    };
    let bytes = |from: &Run, to: &Run| to.size.saturating_sub(from.size).max(1) as f64;
    let slope = |from: &Run, to: &Run| (work(to) - work(from)) / bytes(from, to);
    (slope(b, c) - slope(a, b)) * bytes(b, c) / work(c).max(1.0)
}

fn repeat(part: &[u8], copies: usize) -> Vec<u8> {
    let mut repeated = Vec::new();
    for copy in 0..copies {
        // Of the same length in every copy
        let number = format!("{copy:03}");
        for &byte in part {
            match byte {
                b'$' => repeated.extend_from_slice(number.as_bytes()),
                byte => repeated.push(byte),
            }
        }
    }
    repeated
}

fn run([declarations, attributes, content]: [Vec<u8>; 3], operation: u8) -> Run {
    let mut parts: Vec<&[u8]> = Vec::new();
    if !declarations.is_empty() {
        parts.extend([b"<!DOCTYPE r [", &declarations[..], b"]>"]);
    }
    parts.extend([b"<r ", &attributes[..], b">"]);
    let is_fragment = operation % 8 == 7;
    if !is_fragment {
        parts.push(&content);
    }
    parts.push(b"</r>");
    let input = parts.concat();
    let length = input.len() + if is_fragment { content.len() } else { 0 };
    let piece = usize::from(operation >> 3) + 1;
    // Cut each part on its own: what shares a piece must not depend on the number of
    // copies, or runs differ in linear work.
    let pieces = parts.iter().flat_map(|part| part.chunks(piece));

    work::take();
    let (document, written) = match operation % 8 {
        0 | 1 => {
            let document = parse(input, operation % 8 == 1);
            let written = to_xml(&document);
            (document, written)
        }
        2 => (
            Document::new(lobzique_core::dom::DocumentKind::Xml),
            sax(pieces),
        ),
        3 => (
            Document::new(lobzique_core::dom::DocumentKind::Xml),
            read(pieces),
        ),
        4 | 5 => {
            let document = parse(input, true);
            let options = C14nOptions {
                mode: [
                    C14nMode::Inclusive1_0,
                    C14nMode::Exclusive1_0,
                    C14nMode::Inclusive1_1,
                ][usize::from(operation >> 3) % 3],
                inclusive_prefixes: vec!["p".into(), "#default".into()],
                with_comments: true,
            };
            let root = document.element_children(NodeId::DOCUMENT).next();
            let below = root.and_then(|root| document.first_child(root));
            let subset = match below.filter(|_| operation % 8 == 5) {
                Some(below) => C14nSubset::Tree(below),
                None => C14nSubset::Document,
            };
            let written = canonicalize(&document, subset, &options).unwrap_or_default();
            (document, written.len())
        }
        6 => {
            let document = parse(input, true);
            COMPILED.with(|schema| schema.validate(&document));
            // The messages stop at a limit.
            (document, 0)
        }
        _ => {
            let mut document = parse(input, true);
            let root = document.element_children(NodeId::DOCUMENT).next();
            if let Some(root) = root {
                let namespaces = namespaces_in_scope(&document, root);
                let options = ParseOptions {
                    recover: true,
                    ..ParseOptions::default()
                };
                let inherit = operation & 8 != 0;
                let parser = FragmentParser::new(Input::utf8(content), namespaces, options);
                for node in parser.finish().0.import(&mut document) {
                    _ = document.reparent(root, Position::LastChild, node, inherit);
                }
            }
            let written = to_xml(&document);
            (document, written)
        }
    };
    Run {
        work: work::take(),
        depth: depth(&document),
        size: (length + written) as u64,
    }
}

fn parse(input: Vec<u8>, recover: bool) -> Document {
    let options = ParseOptions {
        recover,
        ..ParseOptions::default()
    };
    let decoder = match recover {
        true => Decoder::utf8().recovering(),
        false => Decoder::utf8(),
    };
    parse_document({ decoder }.decode(input, true), options).document
}

fn to_xml(document: &Document) -> usize {
    let options = AS_XML | FORMAT;
    write(document, NodeId::DOCUMENT, None, b"  ", options).map_or(0, |output| output.bytes.len())
}

fn sax<'a>(pieces: impl Iterator<Item = &'a [u8]>) -> usize {
    let mut parser = SaxParser::new();
    let mut decoder = Decoder::utf8();
    let mut pieces = pieces.peekable();
    let mut size = 0;
    loop {
        while let Some(event) = parser.next_event() {
            size += match &event {
                // They stop at a limit.
                SaxEvent::Error(_) => 0,
                SaxEvent::Characters(text) => text.len(),
                SaxEvent::StartElement { attributes, .. } => 16 * (1 + attributes.len()),
                _ => 1,
            };
            parser.position();
        }
        if !parser.needs_input() {
            return size;
        }
        let piece = pieces.next().unwrap_or_default().to_vec();
        let is_last = pieces.peek().is_none();
        parser.feed(decoder.decode(piece, is_last));
        if is_last {
            parser.finish();
        }
    }
}

fn read<'a>(pieces: impl Iterator<Item = &'a [u8]>) -> usize {
    let mut reader = Reader::in_pieces(ParseOptions::default(), None);
    let mut decoder = Decoder::utf8();
    let mut pieces = pieces.peekable();
    let mut size = 0;
    loop {
        let read = reader.read();
        if reader.needs_input() {
            let piece = pieces.next().unwrap_or_default().to_vec();
            let is_last = pieces.peek().is_none();
            reader.feed(decoder.decode(piece, is_last));
            if is_last {
                reader.finish();
            }
            continue;
        }
        if read != Ok(true) {
            return size;
        }
        size += reader.name().map_or(0, |name| name.len());
        size += reader.value().map_or(0, str::len);
    }
}

fn depth(document: &Document) -> u64 {
    let mut deepest = 0;
    let mut levels = vec![(NodeId::DOCUMENT, 0u64)];
    while let Some((id, level)) = levels.pop() {
        deepest = deepest.max(level);
        levels.extend(document.children(id).map(|child| (child, level + 1)));
    }
    deepest
}
