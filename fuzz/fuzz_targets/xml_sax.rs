#![no_main]

//! `XML::SAX` must find the errors that a parse of the document finds, balance
//! its elements, and give the same events however the input is cut. The first
//! byte has the options, the second the size of the pieces.

use libfuzzer_sys::fuzz_target;
use lobzique_core::xml::{
    detect_encoding, parse_document, Decoder, Detector, Encoding, Input, ParseOptions, SaxEvent,
    SaxParser,
};

fuzz_target!(|data: &[u8]| {
    let [flags, size, input @ ..] = data else {
        return;
    };
    let huge = flags & 1 != 0;
    let whole = events(input, input.len().max(1), huge);
    assert_eq!(events(input, usize::from(*size) + 1, huge), whole);

    let mut depth = 0_usize;
    for event in &whole {
        match event {
            SaxEvent::StartElement { .. } => depth += 1,
            SaxEvent::EndElement(_) => depth = depth.checked_sub(1).expect("it was open"),
            _ => {}
        }
    }
    let errors: Vec<_> = whole
        .into_iter()
        .filter_map(|event| match event {
            SaxEvent::Error(error) => Some(error),
            _ => None,
        })
        .collect();
    assert!(depth == 0 || errors.last().is_some_and(|error| error.is_fatal()));
    let decoded = match detect_encoding(input) {
        Encoding::Utf16Le => Input::utf16(input, false),
        Encoding::Utf16Be => Input::utf16(input, true),
        _ => Input::utf8(input.to_vec()),
    };
    let options = ParseOptions {
        no_blanks: false,
        huge,
        recover: false,
    };
    assert_eq!(parse_document(decoded, options).errors, errors);
});

/// The events, with adjacent text joined.
fn events(input: &[u8], size: usize, huge: bool) -> Vec<SaxEvent> {
    let mut detector = Detector::default();
    let mut decoder = None;
    let mut parser = SaxParser::new();
    parser.set_huge(huge);
    let mut pieces = input.chunks(size).peekable();
    let mut events = Vec::new();
    loop {
        while let Some(event) = parser.next_event() {
            assert!(parser.position() >= (1, 1));
            match (events.last_mut(), event) {
                (Some(SaxEvent::Characters(text)), SaxEvent::Characters(more)) => {
                    text.push_str(&more);
                }
                (_, event) => events.push(event),
            }
        }
        if !parser.needs_input() {
            return events;
        }
        let mut piece = pieces.next().unwrap_or_default().to_vec();
        let is_last = pieces.peek().is_none();
        if decoder.is_none() {
            if let Some((encoding, held)) = detector.detect(&piece, is_last) {
                piece = held;
                decoder = Some(match encoding {
                    Encoding::Utf16Le => Decoder::utf16(false),
                    Encoding::Utf16Be => Decoder::utf16(true),
                    _ => Decoder::utf8(),
                });
            }
        }
        if let Some(decoder) = &mut decoder {
            parser.feed(decoder.decode(piece, is_last));
        }
        if is_last {
            parser.finish();
        }
    }
}
