use super::*;

/// The events of a document that comes in pieces of this many bytes, with
/// adjacent text joined.
fn events(input: &[u8], size: usize) -> Vec<SaxEvent> {
    let mut decoder = Decoder::utf8();
    let mut parser = SaxParser::new();
    let mut pieces = input.chunks(size).peekable();
    let mut events = Vec::new();
    loop {
        while let Some(event) = parser.next_event() {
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
        let piece = pieces.next().unwrap_or_default().to_vec();
        let is_last = pieces.peek().is_none();
        parser.feed(decoder.decode(piece, is_last));
        if is_last {
            parser.finish();
        }
    }
}

#[test]
fn pieces_change_nothing() {
    let inputs = [
        "\u{FEFF}<?xml version='1.0'?>\r\n<!DOCTYPE a [<!ENTITY e \"]>'<b/>\"> <!-- ' --> <?p ' ?>]>\r\n<a xmlns:p='u'>é&e;\r&amp;<p:b c='>'/>]]<![CDATA[]]]]>x<!--->--></a><?q?>\n",
        "<?xml version='1.0?><a b=''/>",
        "<a>]]></a>",
        "<a b='1' <c/></a>",
        "<a>&b c;</a>",
        "<a>&#x;</a>",
        "<a>&#12 ;</a>",
        "<a><!-- -- --></a>",
        "<a><b></a>",
        "<a>x\0</a>",
        "<a",
        "<a>&",
        "",
        " ",
        "x",
        "<a/>x",
        "<!DOCTYPE a [<!ENTITY e 'x]>",
    ];
    for input in inputs {
        let whole = events(input.as_bytes(), usize::MAX);
        for size in 1..8 {
            assert_eq!(events(input.as_bytes(), size), whole, "{input} by {size}");
        }
    }
}

#[test]
fn invalid_bytes_end_the_parse_wherever_they_are_cut() {
    for input in [&b"<a>\xC3\xA9\xC3</a>"[..], b"<a>\xC3", b"<a>\xFF</a>"] {
        let whole = events(input, usize::MAX);
        assert!(matches!(whole.last(), Some(SaxEvent::Error(error)) if error.is_fatal()));
        assert_eq!(events(input, 1), whole);
    }
}

#[test]
fn utf16_cut_inside_a_character() {
    let text = "<a>\u{1F600}é</a>";
    let bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
    for size in 1..6 {
        let mut decoder = Decoder::utf16(true);
        let mut decoded = String::new();
        for piece in bytes.chunks(size) {
            decoded += &decoder.decode(piece.to_vec(), false).text;
        }
        assert_eq!(decoded, text);
        assert!(decoder.decode(Vec::new(), true).error.is_none());
    }
}

#[test]
fn events_come_as_soon_as_their_markup_ends() {
    let mut parser = SaxParser::new();
    let mut names = Vec::new();
    for piece in ["<a", "><b ", "c='>'", "/", ">x", "</a", ">"] {
        parser.feed(Input::utf8(piece.into()));
        let mut count = 0;
        while parser.next_event().is_some() {
            count += 1;
        }
        assert!(parser.needs_input());
        names.push(count);
    }
    assert_eq!(names, [0, 2, 0, 0, 2, 1, 1]);
}

#[test]
fn markup_in_small_pieces_takes_linear_time() {
    let size = if cfg!(miri) { 1 << 8 } else { 1 << 20 };
    for (start, end) in [("<!--", "-->"), ("<b c='", "'/>"), ("<![CDATA[", "]]>")] {
        let input = format!("<a>{start}{}{end}</a>", "x".repeat(size));
        assert_eq!(
            events(input.as_bytes(), 1).len(),
            events(input.as_bytes(), usize::MAX).len()
        );
    }
}

#[test]
fn positions_do_not_depend_on_what_was_dropped() {
    let input = "<a>\n<b/>é\n <c/></a>";
    let mut parser = SaxParser::new();
    let mut positions = Vec::new();
    for character in input.chars() {
        parser.feed(Input::utf8(character.to_string().into()));
        while let Some(event) = parser.next_event() {
            if matches!(event, SaxEvent::StartElement { .. }) {
                positions.push(parser.position());
            }
        }
    }
    assert_eq!(positions, [(1, 3), (2, 3), (3, 4)]);
}

#[test]
fn positions_count_lines_and_characters() {
    let mut parser = SaxParser::new();
    parser.feed(Input::utf8("<a>é\n\né\u{1F600}<b/></a>".into()));
    while !matches!(parser.next_event(), Some(SaxEvent::Characters(_))) {}
    assert!(parser.next_event().is_some());
    assert_eq!(parser.position(), (3, 5));
}

#[test]
fn characters_that_no_document_can_have() {
    for character in ['\0', '\u{1F}', '\u{FFFE}', '\u{FFFF}'] {
        let input = Input::utf8(format!("é\u{FF21}{character}x").into());
        assert_eq!(input.text, "é\u{FF21}");
        assert!(input.error.is_some());
    }
    let allowed = "\t\n\u{7F}\u{85}\u{F000}\u{FEFF}\u{FFFD}\u{1FFFF}";
    let input = Input::utf8(allowed.into());
    assert_eq!(input.text, allowed);
    assert!(input.error.is_none());
}

#[test]
fn duplicate_attributes_among_few_and_many() {
    for count in [2, 8, 9, 40] {
        let names: String = (1..count).map(|index| format!(" b{index}=''")).collect();
        let is_error = |tag: String| {
            let events = events(tag.as_bytes(), usize::MAX);
            matches!(events.last(), Some(SaxEvent::Error(error)) if error.is_fatal())
        };
        assert!(!is_error(format!("<a{names}/>")));
        assert!(is_error(format!("<a{names} b1=''/>")));
    }
}
