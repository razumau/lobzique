#![no_main]

//! A document validated against the SAML schemas, or an input split at a NUL into
//! a schema and a document.

use libfuzzer_sys::fuzz_target;
use lobzique_core::dom::Document;
use lobzique_core::xml::{parse_document, Input, ParseOptions, Schema};

const SCHEMAS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../test/fixtures/ruby-saml/schemas/"
);

thread_local! {
    static SAML: [Schema; 2] =
        ["saml-schema-protocol-2.0.xsd", "saml-schema-metadata-2.0.xsd"].map(|name| {
            let path = format!("{SCHEMAS}{name}");
            let text = std::fs::read(&path).expect("a fixture");
            Schema::new(&parse(&text), Some(&path)).expect("the SAML schemas are valid")
        });
}

fuzz_target!(|data: &[u8]| {
    if let Some(end) = data.iter().position(|&byte| byte == 0) {
        let (schema, document) = (parse(&data[..end]), parse(&data[end + 1..]));
        // Locations are not for the fuzzer to choose.
        if contains(&data[..end], b"schemaLocation") {
            return;
        }
        if let Ok(schema) = Schema::new(&schema, None) {
            schema.validate(&document);
        }
        return;
    }
    let document = parse(data);
    SAML.with(|schemas| {
        for schema in schemas {
            schema.validate(&document);
        }
    });
});

fn contains(text: &[u8], word: &[u8]) -> bool {
    text.windows(word.len()).any(|window| window == word)
}

fn parse(input: &[u8]) -> Document {
    parse_document(Input::utf8(input.to_vec()), ParseOptions::default()).document
}
