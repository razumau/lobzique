#![no_main]

//! Random sequences of tree operations must leave every link consistent,
//! whether each operation succeeds or is refused. The operations run
//! across an HTML document and an XML document, both parsed from the input. Node
//! comparisons must be consistent, and the documents must serialize as XML
//! and XHTML.
//!
//! The input is markup, a zero byte, and operations of four bytes
//! each. Namespaces and their definitions come from the markup
//! and from the operations that add them. Slices of the markup give the names,
//! text and fragments for the operations.

use libfuzzer_sys::fuzz_target;
use lobzique_core::dom::{
    CopyDepth, Doctype, Document, DocumentKind, LocalName, NamespaceRef, NodeId, Position, QualName,
};
use lobzique_core::html5::{parse_document, parse_fragment, Context, ContextNamespace, Options};
use lobzique_core::xml::{
    self, namespaces_in_scope, save_options::*, FragmentParser, Input, ParseOptions,
};

/// Each copy of a copy can double a document.
const MAX_NODES: usize = 1 << 16;

/// Copies of long text outgrow the RSS limit well before `MAX_NODES`.
const MAX_HEAP: usize = 32 << 20;

const POSITIONS: [Position; 4] = [
    Position::LastChild,
    Position::Before,
    Position::After,
    Position::Replace,
];

const PREFIXES: [Option<&str>; 4] = [None, Some("svg"), Some("x"), Some("")];

const HREFS: [&str; 5] = [
    "",
    "urn:x",
    "http://www.w3.org/2000/svg",
    "http://www.w3.org/1998/Math/MathML",
    "http://www.w3.org/1999/xhtml",
];

fuzz_target!(|data: &[u8]| {
    let (markup, ops) = match data.iter().position(|&byte| byte == 0) {
        Some(end) => (&data[..end], &data[end + 1..]),
        None => (data, &[][..]),
    };
    // Nokogiri's defaults. Without a depth limit, deep input is quadratic.
    let options = Options {
        max_attributes: Some(400),
        max_errors: Some(0),
        max_tree_depth: Some(400),
        parse_noscript_content_as_text: false,
        keep_bom: false,
    };
    let parsed = parse_document(markup, &options).map(|(document, _)| document);
    let xml_options = ParseOptions {
        recover: true,
        ..ParseOptions::default()
    };
    let mut docs = [
        parsed.unwrap_or_else(|_| Document::new(DocumentKind::Html)),
        xml::parse_document(Input::utf8(markup.to_vec()), xml_options).document,
    ];
    let bytes = |at: u8, length: u8| {
        let start = markup.len() * usize::from(at) / 256;
        let end = markup.len().min(start + usize::from(length % 32));
        &markup[start..end]
    };
    // An empty name keeps its prefix, as in Nokogiri, but `check_invariants`
    // takes that for a badly split name.
    let name = |at: u8, length: u8| match bytes(at, length) {
        b"" => "x".to_owned(),
        name => String::from_utf8_lossy(name).into_owned(),
    };

    let href = |at: u8, flags: u8| HREFS[usize::from(at ^ (flags >> 1)) % HREFS.len()];

    for &[kind, x, y, flags] in ops.as_chunks::<4>().0 {
        if docs
            .iter()
            .any(|doc| doc.node_ids().len() > MAX_NODES || doc.heap_size() > MAX_HEAP)
        {
            break;
        }
        let [this, other] = &mut docs;
        let (doc, other) = if flags & 1 == 0 {
            (this, other)
        } else {
            (other, this)
        };
        let pick = |doc: &Document, byte: u8| {
            let ids: Vec<NodeId> = doc.node_ids().collect();
            ids[byte as usize % ids.len()]
        };
        let (a, b, foreign) = (pick(doc, x), pick(doc, y), pick(other, y));
        let position = POSITIONS[(flags >> 1) as usize % POSITIONS.len()];
        let depth = CopyDepth::from_level(i32::from(flags >> 3) % 3);
        let inherit = flags & 0x80 != 0;
        match kind % 23 {
            0 => _ = doc.create_element_named(&name(x, y)),
            1 => _ = doc.create_text(bytes(x, y).to_vec()),
            2 => {
                let local = LocalName::from(name(x, y));
                _ = doc.create_attribute(QualName::new(None, Default::default(), local), Vec::new())
            }
            3 => _ = doc.create_fragment(),
            4 => _ = doc.append_child(a, b),
            5 => _ = doc.insert_before(a, b),
            6 => _ = doc.append_attribute(a, b),
            7 => doc.detach(a),
            8 => _ = doc.reparent(a, position, b, inherit),
            9 => _ = doc.reparent_from(a, position, other, foreign, inherit),
            10 => _ = doc.copy(a, depth),
            11 => _ = doc.import(other, foreign, depth),
            12 => doc.set_content(a, bytes(y, flags).to_vec()),
            13 => _ = doc.set_attribute(a, &name(y, flags), bytes(flags, x).to_vec()),
            14 => doc.set_name(a, &name(y, flags)),
            15 => _ = doc.set_root((flags & 0x10 == 0).then_some(a)),
            16 => {
                _ = doc.create_internal_subset(Doctype {
                    name: bytes(x, y).to_vec(),
                    public_id: None,
                    system_id: None,
                    internal_subset: None,
                })
            }
            17 if flags & 0x10 != 0 => _ = doc.create_entity_reference(bytes(x, y).to_vec()),
            17 => _ = doc.create_cdata(bytes(x, y).to_vec()),
            18 => {
                // Enough comparisons to number the nodes. Each is checked
                // against its reverse.
                for id in doc.node_ids().collect::<Vec<_>>() {
                    let order = doc.document_order(a, id);
                    assert_eq!(
                        order.map(|order| order.reverse()),
                        doc.document_order(id, a)
                    );
                }
            }
            19 if flags & 0x10 != 0 => {
                let input = Input::utf8(bytes(x, y).to_vec());
                let namespaces = namespaces_in_scope(doc, a);
                let (parsed, _) = FragmentParser::new(input, namespaces, xml_options).finish();
                for node in parsed.import(doc) {
                    _ = doc.append_child(a, node);
                }
            }
            19 => {
                let fragment = doc.create_fragment();
                let context = Context::new(ContextNamespace::Html, "body");
                _ = parse_fragment(doc, fragment, bytes(x, y), &context, &options);
            }
            20 => {
                let prefix = (flags & 0x10 == 0).then(|| name(x, y));
                _ = doc.add_namespace_definition(a, prefix.as_deref(), href(y, flags));
            }
            21 => {
                let namespace = NamespaceRef {
                    prefix: PREFIXES[usize::from(flags >> 5) % PREFIXES.len()],
                    href: href(y, flags),
                };
                doc.set_namespace(a, (flags & 0x10 == 0).then(|| namespace.into()));
            }
            _ => *doc = doc.copy_document(flags & 0x10 == 0),
        }
    }
    for doc in &docs {
        if let Err(violation) = doc.check_invariants() {
            panic!("{violation}");
        }
        for options in [AS_XML | FORMAT, AS_XHTML | FORMAT] {
            _ = xml::write(doc, NodeId::DOCUMENT, None, b"  ", options);
        }
    }
});
