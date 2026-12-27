use super::*;

fn reader(input: &str) -> Reader {
    Reader::new(Input::utf8(input.into()), ParseOptions::default(), None)
}

fn outer_xml(reader: &mut Reader) -> String {
    String::from_utf8(reader.outer_xml().unwrap().unwrap()).unwrap()
}

fn names(reader: &mut Reader) -> Vec<String> {
    let mut names = Vec::new();
    while reader.read().unwrap() {
        names.extend(reader.name());
    }
    names
}

#[test]
fn only_written_end_tags_are_nodes() {
    assert_eq!(
        names(&mut reader("<a><b/><c></c></a>")),
        ["a", "b", "c", "c", "a"]
    );
}

#[test]
fn looking_ahead_moves_nothing() {
    let input = "<a xmlns='u'><b><c/>x</b><d/></a>";
    let mut plain = reader(input);
    let mut looking = reader(input);
    while plain.read().unwrap() {
        assert!(looking.read().unwrap());
        looking.outer_xml().unwrap();
        looking.inner_xml().unwrap();
        assert_eq!(looking.node_type(), plain.node_type());
        assert_eq!(looking.name(), plain.name());
        assert_eq!(looking.depth(), plain.depth());
    }
    assert!(!looking.read().unwrap());
    assert_eq!(looking.state(), ReaderState::EndOfFile);
}

#[test]
fn markup_inside_markup_read_ahead() {
    let mut reader = reader("<a><b><c>x</c></b><b/></a>");
    reader.read().unwrap();
    assert_eq!(outer_xml(&mut reader), "<a><b><c>x</c></b><b/></a>");
    reader.read().unwrap();
    assert_eq!(outer_xml(&mut reader), "<b><c>x</c></b>");
    reader.read().unwrap();
    assert_eq!(outer_xml(&mut reader), "<c>x</c>");
}

#[test]
fn an_error_ahead_is_met_twice_and_reported_once() {
    let mut reader = reader("<a><b/></c>");
    reader.read().unwrap();
    assert_eq!(reader.outer_xml(), Err(ReadFailed));
    assert_eq!(reader.take_errors().len(), 1);
    assert_eq!(reader.read(), Ok(true));
    assert_eq!(reader.name().as_deref(), Some("b"));
    assert_eq!(reader.read(), Err(ReadFailed));
    assert_eq!(reader.read(), Err(ReadFailed));
    assert_eq!(reader.take_errors(), []);
    assert_eq!(reader.node_type(), ReaderNodeType::None);
}

#[test]
fn deep_content_needs_no_stack() {
    let depth = 2000;
    let input = "<a>".repeat(depth) + &"</a>".repeat(depth);
    let options = ParseOptions {
        huge: true,
        ..ParseOptions::default()
    };
    let mut reader = Reader::new(Input::utf8(input.into()), options, None);
    reader.read().unwrap();
    assert_eq!(outer_xml(&mut reader).matches("<a").count(), depth);
}
