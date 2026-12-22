#![no_main]

//! Input parsed as an XML document or as a fragment must leave a consistent
//! tree. A well-formed document must be well-formed when it is written, and come
//! back the same. The first byte has the options.

use libfuzzer_sys::fuzz_target;
use lobzique_core::dom::{Document, DocumentKind, NodeId};
use lobzique_core::xml::{
    detect_encoding, namespaces_in_scope, parse_document, save_options::*, write, Encoding,
    FragmentParser, Input, ParseOptions,
};

fuzz_target!(|data: &[u8]| {
    let Some((&flags, input)) = data.split_first() else {
        return;
    };
    let options = ParseOptions {
        no_blanks: flags & 1 != 0,
        huge: flags & 2 != 0,
    };
    if flags & 4 != 0 {
        parse_fragment(input, options);
        return;
    }
    let decoded = match detect_encoding(input) {
        Encoding::Utf16Le => Input::utf16(input, false),
        Encoding::Utf16Be => Input::utf16(input, true),
        _ => Input::utf8(input.to_vec()),
    };
    let parsed = parse_document(decoded, options);
    check(&parsed.document);
    let written = to_xml(&parsed.document);
    let encoding = (flags & 8 != 0).then_some(&b"UTF-8"[..]);
    write(&parsed.document, NodeId::DOCUMENT, encoding, b"", FORMAT | AS_HTML)
        .expect("XML documents have HTML output");
    // A carriage return in an entity can reach a comment, a CDATA section or
    // a processing instruction, which have no way to write it.
    if !parsed.is_well_formed() || written.contains(&b'\r') {
        return;
    }
    let again = parse_document(
        Input::utf8(written.clone()),
        ParseOptions {
            no_blanks: false,
            ..options
        },
    );
    assert!(again.is_well_formed(), "{:?}", again.errors);
    assert_eq!(
        String::from_utf8_lossy(&to_xml(&again.document)),
        String::from_utf8_lossy(&written)
    );
});

fn parse_fragment(input: &[u8], options: ParseOptions) {
    let context = b"<a xmlns='u' xmlns:p='v'/>".to_vec();
    let mut document = parse_document(Input::utf8(context), ParseOptions::default()).document;
    let root = document.first_child(NodeId::DOCUMENT).expect("has a root");
    let namespaces = namespaces_in_scope(&document, root);
    let (fragment, _) =
        FragmentParser::new(Input::utf8(input.to_vec()), namespaces, options).finish();
    for node in fragment.import(&mut document) {
        document
            .append_child(root, node)
            .expect("content goes into an element");
    }
    check(&document);
    let mut html = Document::new(DocumentKind::Html);
    fragment.import(&mut html);
    check(&html);
}

fn check(document: &Document) {
    if let Err(violation) = document.check_invariants() {
        panic!("{violation}");
    }
}

fn to_xml(document: &Document) -> Vec<u8> {
    let encoding = Some(&b"UTF-8"[..]);
    write(document, NodeId::DOCUMENT, encoding, b"", NO_XHTML)
        .expect("not HTML output")
        .bytes
}
