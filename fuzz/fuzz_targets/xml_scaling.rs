#![no_main]

//! Catches superlinear work in the XML code, as html5_scaling does for HTML,
//! by the same rule: per byte of input and output, going from 2K to 4K copies can cost
//! at most RATIO times what going from K to 2K does.
//!
//! What is repeated is declarations, attributes of the root, and its content, all
//! three at once, so that the work for each pair of them shows. A `$` in them is the
//! number of the copy, so that names and values can be distinct.
//!
//! The first byte picks what is done with the document. The declarations are up to the
//! first line feed, the attributes up to the second, and the content is the rest.
//! Seeds are in fuzz/seeds/xml_scaling.

use libfuzzer_sys::fuzz_target;
use lobzique_core::dom::{Document, NodeId};
use lobzique_core::work;
use lobzique_core::xml::{
    canonicalize, namespaces_in_scope, parse_document, save_options::*, write, C14nMode,
    C14nOptions, C14nSubset, Decoder, FragmentParser, Input, ParseOptions, Reader, SaxEvent, SaxParser,
    Schema,
};

/// More than for HTML: most of this work is done per byte, and with few copies hides
/// what is done per pair of them.
const K: usize = 24;
const MAX_UNIT: usize = 256;
const RATIO: (u128, u128) = (3, 2);
const SLACK: u64 = 256;

const SCHEMA: &str = include_str!("xml_scaling.xsd");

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
    COMPILED.with(|_| {});
    let mut parts = unit.splitn(3, |&byte| byte == b'\n');
    let mut part = || parts.next().unwrap_or_default();
    let parts = [part(), part(), part()];
    let runs =
        [K, 2 * K, 4 * K].map(|copies| run(parts.map(|part| repeat(part, copies)), operation));
    let [a, b, c] = &runs;
    let delta = |from: &Run, to: &Run, field: fn(&Run) -> u64| {
        u128::from(field(to).saturating_sub(field(from)))
    };
    let size = |from: &Run, to: &Run| delta(from, to, |r| r.size).max(1);
    let (first, first_size) = (delta(a, b, |r| r.work), size(a, b));
    let (second, second_size) = (delta(b, c, |r| r.work), size(b, c));
    let (numerator, denominator) = RATIO;
    let deeper = u128::from(c.depth.max(b.depth) + 1);
    let allowed = (numerator * first + denominator * u128::from(SLACK)) * second_size * deeper;
    let is_steep = denominator * second * first_size * u128::from(b.depth + 1) > allowed;
    // Work that arrives in a step can miss from the first difference. It doesn't
    // raise the cost of a byte.
    let total = |run: &Run| (u128::from(run.work), u128::from(run.size));
    let ((least, least_size), (most, most_size)) = (total(a), total(c));
    let is_costlier = denominator * most * least_size * u128::from(a.depth + 1)
        > numerator * least * most_size * deeper;
    assert!(
        !(is_steep && is_costlier),
        "work for {K}, {} and {} copies: {:?} (depths {:?}, sizes {:?})",
        2 * K,
        4 * K,
        runs.each_ref().map(|run| run.work),
        runs.each_ref().map(|run| run.depth),
        runs.each_ref().map(|run| run.size),
    );
});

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
    let mut input = Vec::new();
    if !declarations.is_empty() {
        input.extend([b"<!DOCTYPE r [", &declarations[..], b"]>"].concat());
    }
    let start = [b"<r ", &attributes[..], b">"].concat();
    let is_fragment = operation % 8 == 7;
    if is_fragment {
        input.extend([&start[..], b"</r>"].concat());
    } else {
        input.extend([&start[..], &content[..], b"</r>"].concat());
    }
    let length = input.len() + if is_fragment { content.len() } else { 0 };
    let piece = usize::from(operation >> 3) + 1;

    work::take();
    let (document, written) = match operation % 8 {
        0 | 1 => {
            let document = parse(input, operation % 8 == 1);
            let written = to_xml(&document);
            (document, written)
        }
        2 => (
            Document::new(lobzique_core::dom::DocumentKind::Xml),
            sax(&input, piece),
        ),
        3 => (
            Document::new(lobzique_core::dom::DocumentKind::Xml),
            read(&input, piece),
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
                let parser = FragmentParser::new(Input::utf8(content), namespaces, options);
                for node in parser.finish().0.import(&mut document) {
                    _ = document.append_child(root, node);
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

fn sax(input: &[u8], piece: usize) -> usize {
    let mut parser = SaxParser::new();
    let mut decoder = Decoder::utf8();
    let mut pieces = input.chunks(piece).peekable();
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

fn read(input: &[u8], piece: usize) -> usize {
    let mut reader = Reader::in_pieces(ParseOptions::default(), None);
    let mut decoder = Decoder::utf8();
    let mut pieces = input.chunks(piece).peekable();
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
