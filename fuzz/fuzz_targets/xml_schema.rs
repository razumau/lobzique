#![no_main]

//! A document validated against the SAML schemas, or an input split at its NULs
//! into a schema, the files of FILES, and a document. The schema can include, import
//! and redefine the files and itself. A schema that only includes it must
//! say the same about the document.

use libfuzzer_sys::fuzz_target;
use lobzique_core::dom::{Document, NodeId, NodeKind};
use lobzique_core::xml::{parse_document, Input, ParseOptions, Parsed, Schema, SchemaFiles};
use std::io;
use std::path::{Component, Path, PathBuf};

const SCHEMAS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../test/fixtures/ruby-saml/schemas/"
);

const MAIN: &str = "/s/main.xsd";
const FILES: [&str; 5] = [
    "/s/a.xsd",
    "/s/b.xsd",
    "/s/c.xsd",
    "/s/d/a.xsd",
    "/s/d/b.xsd",
];

thread_local! {
    static SAML: [Schema; 2] =
        ["saml-schema-protocol-2.0.xsd", "saml-schema-metadata-2.0.xsd"].map(|name| {
            let path = format!("{SCHEMAS}{name}");
            let text = std::fs::read(&path).expect("a fixture");
            Schema::new(&parse(&text).document, Some(&path)).expect("the SAML schemas are valid")
        });
}

fuzz_target!(|data: &[u8]| {
    let mut parts: Vec<&[u8]> = data.split(|&byte| byte == 0).collect();
    let document = parse(parts.pop().expect("a split has a part")).document;
    if parts.is_empty() {
        SAML.with(|schemas| {
            for schema in schemas {
                schema.validate(&document);
            }
        });
        return;
    }
    let files = Memory(std::iter::once(MAIN).chain(FILES).zip(parts).collect());
    let main = parse(files.0[0].1);
    let schema = Schema::with_files(&main.document, Some(MAIN), &files);
    let found = schema.as_ref().map(|schema| schema.validate(&document));
    if !main.is_well_formed() {
        return;
    }
    let wrapper = parse(&including(&main.document));
    assert!(wrapper.is_well_formed(), "{:?}", wrapper.errors);
    let wrapper = Schema::with_files(&wrapper.document, Some("/s/wrapper.xsd"), &files);
    match (found, wrapper) {
        (Ok(found), Ok(wrapper)) => assert_eq!(wrapper.validate(&document), found),
        (Err(_), Err(_)) => {}
        (found, wrapper) => panic!("{found:?}, and included: {:?}", wrapper.err()),
    }
});

/// Whatever the locations are, nothing is read from the disk.
struct Memory<'a>(Vec<(&'static str, &'a [u8])>);

impl SchemaFiles for Memory<'_> {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        let path = normal(path);
        let found = self.0.iter().find(|(name, _)| path == Path::new(name));
        found
            .map(|(_, text)| text.to_vec())
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        let path = normal(path);
        let exists = self
            .0
            .iter()
            .any(|(name, _)| Path::new(name).starts_with(&path));
        exists
            .then_some(path)
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}

fn normal(path: &Path) -> PathBuf {
    let mut normal = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => _ = normal.pop(),
            component => normal.push(component),
        }
    }
    normal
}

fn including(schema: &Document) -> Vec<u8> {
    let target = schema
        .element_children(NodeId::DOCUMENT)
        .next()
        .and_then(|root| {
            schema.attributes(root).iter().find_map(|&id| {
                let NodeKind::Attribute(attribute) = schema.node_kind(id) else {
                    return None;
                };
                (attribute.name.ns.is_empty() && &*attribute.name.local == "targetNamespace")
                    .then(|| String::from_utf8_lossy(&attribute.value).into_owned())
            })
        });
    let target = target.map(|target| {
        let escaped: String = target
            .chars()
            .map(|c| match c {
                '&' | '<' | '\'' | '\t' | '\n' | '\r' => format!("&#{};", c as u32),
                c => c.into(),
            })
            .collect();
        format!(" targetNamespace='{escaped}'")
    });
    format!(
        "<schema xmlns='http://www.w3.org/2001/XMLSchema'{}>\
         <include schemaLocation='main.xsd'/></schema>",
        target.unwrap_or_default()
    )
    .into_bytes()
}

fn parse(input: &[u8]) -> Parsed {
    parse_document(Input::utf8(input.to_vec()), ParseOptions::default())
}
