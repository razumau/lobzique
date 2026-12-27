#![no_main]

//! The cursor of `XML::Reader` must find the errors and the elements that a parse
//! of the document finds, and neither looking ahead for markup nor input that comes in pieces may
//! change what it reads. The first byte has the options, the second says where
//! to look ahead and how to cut the input.

use libfuzzer_sys::fuzz_target;
use lobzique_core::dom::{Document, NodeId, NodeKind};
use lobzique_core::xml::{
    detect_encoding, parse_document, Decoder, Encoding, Input, ParseOptions, ReadFailed, Reader,
    ReaderNodeType, ReaderState,
};

/// Each costs as much as the content of its element.
const MAX_LOOKS: usize = 8;

fuzz_target!(|data: &[u8]| {
    let [flags, stride, input @ ..] = data else {
        return;
    };
    let options = ParseOptions {
        no_blanks: flags & 1 != 0,
        huge: flags & 2 != 0,
        recover: false,
    };
    let stride = usize::from(*stride) + 1;
    let url = (flags & 4 != 0).then(|| "http://example.com/a/b?c".to_owned());
    let decoder = || match detect_encoding(input) {
        Encoding::Utf16Le => Decoder::utf16(false),
        Encoding::Utf16Be => Decoder::utf16(true),
        _ => Decoder::utf8(),
    };
    let mut fed = Fed {
        reader: Reader::in_pieces(options, url.clone()),
        decoder: decoder(),
        pieces: input.chunks(stride).collect(),
    };
    fed.pieces.reverse();
    let input = decoder().decode(input.to_vec(), true);
    let parsed = parse_document(input.clone(), options);
    let mut plain = Reader::new(input.clone(), options, url.clone());
    let mut looking = Reader::new(input, options, url);

    let mut elements = parsed
        .document
        .descendants(NodeId::DOCUMENT)
        .filter(|&id| matches!(parsed.document.node_kind(id), NodeKind::Element(_)));
    let mut index = 0;
    loop {
        let read = plain.read();
        assert_eq!(looking.read(), read);
        assert_eq!(answers(&looking), answers(&plain));
        assert_eq!(fed.read(), read);
        assert_eq!(answers(&fed.reader), answers(&plain));
        if read != Ok(true) {
            assert_eq!(read == Err(ReadFailed), !parsed.is_well_formed());
            assert_eq!(plain.state() == ReaderState::Error, read.is_err());
            break;
        }
        if plain.node_type() == ReaderNodeType::Element {
            let element = elements.next().expect("the parse finds it too");
            check_element(&plain, &parsed.document, element);
        }
        if index % stride == 0 && index / stride < MAX_LOOKS {
            look(&mut looking, options);
        }
        index += 1;
    }
    let errors = plain.take_errors();
    assert_eq!(errors, parsed.errors);
    assert_eq!(looking.take_errors(), errors);
    assert_eq!(fed.reader.take_errors(), errors);
});

struct Fed<'a> {
    reader: Reader,
    decoder: Decoder,
    /// The next one last
    pieces: Vec<&'a [u8]>,
}

impl Fed<'_> {
    fn read(&mut self) -> Result<bool, ReadFailed> {
        loop {
            let read = self.reader.read();
            if !self.reader.needs_input() {
                return read;
            }
            let piece = self.pieces.pop().unwrap_or_default().to_vec();
            let is_last = self.pieces.is_empty();
            self.reader.feed(self.decoder.decode(piece, is_last));
            if is_last {
                self.reader.finish();
            }
        }
    }
}

fn look(reader: &mut Reader, options: ParseOptions) {
    let inner = reader.inner_xml();
    let outer = reader.outer_xml();
    assert_eq!(inner.is_err(), outer.is_err());
    let Ok(Some(outer)) = outer else {
        return;
    };
    // An unresolved prefix or a carriage return has no markup that reads back.
    if reader.node_type() == ReaderNodeType::Element && !outer.contains(&b'\r') {
        // The markup has no DTD, so its references need one that was not read.
        let mut markup = b"<!DOCTYPE a SYSTEM 'a'>".to_vec();
        markup.extend(outer);
        let again = parse_document(Input::utf8(markup), options);
        assert!(again.is_well_formed(), "{:?}", again.errors);
    }
}

fn check_element(reader: &Reader, document: &Document, id: NodeId) {
    let NodeKind::Element(element) = document.node_kind(id) else {
        unreachable!("only elements are compared");
    };
    let namespace = document.namespace(id);
    assert_eq!(reader.local_name(), Some(&*element.name.local));
    assert_eq!(reader.prefix(), namespace.and_then(|ns| ns.prefix));
    assert_eq!(reader.namespace_uri(), namespace.map(|ns| ns.href));
    let defined = element.namespace_definitions.iter();
    let defined = defined.map(|ns| (ns.prefix.as_deref(), &*ns.href));
    assert!(reader.namespaces().eq(defined.clone()));
    for (prefix, href) in defined {
        let name = prefix.map_or("xmlns".to_owned(), |prefix| format!("xmlns:{prefix}"));
        assert_eq!(reader.attribute(&name), Some(href), "{name}");
    }
    let attributes = document.attributes(id);
    assert_eq!(reader.attributes().count(), attributes.len());
    for (&id, given) in attributes.iter().zip(reader.attributes()) {
        let NodeKind::Attribute(attribute) = document.node_kind(id) else {
            unreachable!("elements have only attributes there");
        };
        let value = std::str::from_utf8(&attribute.value).expect("it was UTF-8");
        assert_eq!(given, (&*attribute.name.local, value));
        let prefix = document.namespace(id).and_then(|ns| ns.prefix);
        let name = match prefix {
            Some(prefix) => format!("{prefix}:{}", attribute.name.local),
            None => attribute.name.local.to_string(),
        };
        // One that has no namespace although it is written with a prefix has no name.
        if prefix.is_some() || !name.contains(':') {
            assert_eq!(reader.attribute(&name), Some(value), "{name}");
        }
    }
}

#[derive(Debug, PartialEq)]
struct Answers {
    node_type: ReaderNodeType,
    depth: usize,
    name: Option<String>,
    value: Option<String>,
    local_name: Option<String>,
    prefix: Option<String>,
    namespace_uri: Option<String>,
    is_empty_element: bool,
    has_value: bool,
    has_attributes: bool,
    named_attributes: Vec<(String, String)>,
    namespaces: Vec<(Option<String>, String)>,
    lang: Option<String>,
    base_uri: Option<String>,
    attributes: Vec<Option<String>>,
}

fn answers(reader: &Reader) -> Answers {
    let owned = |text: Option<&str>| text.map(str::to_owned);
    Answers {
        node_type: reader.node_type(),
        depth: reader.depth(),
        name: reader.name(),
        value: owned(reader.value()),
        local_name: owned(reader.local_name()),
        prefix: owned(reader.prefix()),
        namespace_uri: owned(reader.namespace_uri()),
        is_empty_element: reader.is_empty_element(),
        has_value: reader.has_value(),
        has_attributes: reader.has_attributes(),
        named_attributes: reader
            .attributes()
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect(),
        namespaces: reader
            .namespaces()
            .map(|(prefix, href)| (owned(prefix), href.to_owned()))
            .collect(),
        lang: owned(reader.lang()),
        base_uri: reader.base_uri(),
        attributes: (0..reader.attribute_count())
            .map(|index| owned(reader.attribute_at(index)))
            .collect(),
    }
}
