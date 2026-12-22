#![no_main]

//! The cursor of `XML::Reader` must find what a parse of the document finds,
//! and looking ahead for markup must not change what it reads. The first byte
//! has the options, the second says where to look ahead.

use libfuzzer_sys::fuzz_target;
use lobzique_core::xml::{
    parse_document, Input, ParseOptions, ReadFailed, Reader, ReaderNodeType, ReaderState,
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
    };
    let stride = usize::from(*stride) + 1;
    let url = (flags & 4 != 0).then(|| "http://example.com/a/b?c".to_owned());
    let input = Input::utf8(input.to_vec());
    let parsed = parse_document(input.clone(), options);
    let mut plain = Reader::new(input.clone(), options, url.clone());
    let mut looking = Reader::new(input, options, url);

    let mut index = 0;
    loop {
        let read = plain.read();
        assert_eq!(looking.read(), read);
        assert_eq!(answers(&looking), answers(&plain));
        if read != Ok(true) {
            assert_eq!(read == Err(ReadFailed), !parsed.is_well_formed());
            assert_eq!(plain.state() == ReaderState::Error, read.is_err());
            break;
        }
        if index % stride == 0 && index / stride < MAX_LOOKS {
            look(&mut looking, options);
        }
        index += 1;
    }
    let errors = plain.take_errors();
    assert_eq!(errors, parsed.errors);
    assert_eq!(looking.take_errors(), errors);
});

fn look(reader: &mut Reader, options: ParseOptions) {
    let inner = reader.inner_xml();
    let outer = reader.outer_xml();
    assert_eq!(inner.is_err(), outer.is_err());
    let Ok(Some(outer)) = outer else {
        return;
    };
    // An unresolved prefix or a carriage return has no markup that reads back.
    if reader.node_type() == ReaderNodeType::Element && !outer.contains(&b'\r') {
        let again = parse_document(Input::utf8(outer), options);
        assert!(again.is_well_formed(), "{:?}", again.errors);
    }
}

#[derive(Debug, PartialEq)]
struct Answers {
    node_type: ReaderNodeType,
    depth: usize,
    name: Option<String>,
    value: Option<String>,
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
        lang: owned(reader.lang()),
        base_uri: reader.base_uri(),
        attributes: (0..reader.attribute_count())
            .map(|index| owned(reader.attribute_at(index)))
            .collect(),
    }
}
