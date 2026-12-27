use super::save_options::*;
use super::*;
use crate::dom::{Document, NodeId, NodeKind};

fn parse(input: &str) -> Parsed {
    let parsed = parse_document(Input::utf8(input.into()), ParseOptions::default());
    parsed.document.check_invariants().unwrap();
    parsed
}

fn well_formed(input: &str) -> Document {
    let parsed = parse(input);
    assert_eq!(parsed.errors, [], "{input}");
    parsed.document
}

fn xml(document: &Document) -> String {
    let output = write(
        document,
        NodeId::DOCUMENT,
        Some(b"UTF-8"),
        b"",
        NO_DECLARATION,
    );
    let mut output = String::from_utf8(output.unwrap().bytes).unwrap();
    assert_eq!(output.pop(), Some('\n'));
    output
}

/// The tree so far and the code of the fatal error.
fn failure(input: &str) -> (String, Code) {
    let parsed = parse(input);
    assert!(!parsed.is_well_formed(), "{input}");
    let code = parsed.errors.last().unwrap().code;
    let empty = parsed.document.first_child(NodeId::DOCUMENT).is_none();
    let tree = if empty {
        String::new()
    } else {
        xml(&parsed.document)
    };
    (tree, code)
}

fn codes(input: &str) -> Vec<Code> {
    parse(input).errors.iter().map(|error| error.code).collect()
}

#[test]
fn documents_come_back_as_they_were() {
    for input in [
        "<a/>",
        "<a b=\"1\" c=\"&lt;&quot;&#10;\">x<b/>y<!-- c --><?p some data?><![CDATA[<&]]>z</a>",
        "<?style x?>\n<!DOCTYPE a PUBLIC \"p\" \"s\">\n<a/>\n<!--end-->",
        "<!DOCTYPE a [<!ELEMENT a (b, (c | d)*)?> ]>\n<a/>",
        "<a xmlns=\"u\" xmlns:p=\"v\" p:k=\"1\"><p:b/><c xmlns=\"\"/></a>",
        "<\u{e9}l\u{e9}ment \u{4e00}=\"\u{1f600}\"/>",
    ] {
        assert_eq!(xml(&well_formed(input)), input);
    }
}

#[test]
fn the_declaration_goes_to_the_document() {
    let document = well_formed("<?xml version='1.1' encoding=\"utf-8\" standalone = 'no' ?><a/>");
    assert_eq!(document.version(), Some(&b"1.1"[..]));
    assert_eq!(document.encoding(), Some(&b"utf-8"[..]));
    assert_eq!(document.standalone(), Some(false));
    let document = well_formed("\u{FEFF}<a/>");
    assert_eq!(document.version(), Some(&b"1.0"[..]));
    assert_eq!(document.encoding(), None);
    assert_eq!(document.standalone(), None);
    for input in [
        "<?xml version='1.0'encoding='utf-8'?><a/>",
        "<?xml version='1.0' standalone='maybe'?><a/>",
        "<?xml encoding='utf-8'?><a/>",
    ] {
        assert_eq!(
            failure(input),
            (String::new(), Code::XmlDeclaration),
            "{input}"
        );
    }
    assert_eq!(failure("<?xml version='2.0'?><a/>").1, Code::UnknownVersion);
    assert_eq!(
        failure(" <?xml version='1.0'?><a/>").1,
        Code::ReservedTarget
    );
}

#[test]
fn a_fatal_error_keeps_the_tree_before_it() {
    assert_eq!(
        failure("<a><b>text"),
        ("<a><b>text</b></a>".into(), Code::TagNotFinished)
    );
    assert_eq!(
        failure("<a>x</b><c/>"),
        ("<a>x</a>".into(), Code::TagMismatch)
    );
    assert_eq!(
        failure("<a>x &amp; y & z</a>"),
        ("<a>x &amp; y </a>".into(), Code::NameRequired)
    );
    assert_eq!(failure("<a/><b/>"), ("<a/>".into(), Code::DocumentEnd));
    assert_eq!(
        failure("<a><b c='1' c='2'/></a>"),
        ("<a/>".into(), Code::DuplicateAttribute)
    );
    assert_eq!(
        failure("<a>x]]>y</a>"),
        ("<a>x</a>".into(), Code::CDataEndInText)
    );
    for input in ["", " ", "plain"] {
        assert_eq!(failure(input), (String::new(), Code::DocumentEmpty));
    }
}

#[test]
fn errors_have_a_line_and_a_column() {
    let parsed = parse("<a>\r\n  <x:b/>\n\u{e9}<c></d></a>");
    let at: Vec<_> = parsed.errors.iter().map(|e| (e.line, e.column)).collect();
    assert_eq!(at, [(2, 9), (3, 7)]);
}

#[test]
fn undecodable_input_ends_the_parse_where_it_is() {
    let parse = |input| parse_document(input, ParseOptions::default());
    let parsed = parse(Input::utf8(b"<a>x\xFFy</a>".to_vec()));
    assert_eq!(xml(&parsed.document), "<a>x</a>");
    assert_eq!(parsed.errors[0].code, Code::InvalidEncoding);
    assert_eq!((parsed.errors[0].line, parsed.errors[0].column), (1, 5));
    let parsed = parse(Input::utf8(b"<a/>\0".to_vec()));
    assert_eq!(xml(&parsed.document), "<a/>");
    assert_eq!(parsed.errors[0].code, Code::InvalidCharacter);
    let parsed = parse(Input::utf16(b"\xFF\xFE<\0a\0/\0>\0", false));
    assert!(parsed.is_well_formed());
    let parsed = parse(Input::utf16(b"\0<\0a\0>\xD8\0\0<", true));
    assert_eq!(parsed.errors[0].code, Code::InvalidEncoding);
    let parsed = parse(Input::unsupported("nope"));
    assert_eq!(parsed.errors[0].code, Code::UnsupportedEncoding);
}

#[test]
fn encodings_are_detected() {
    use Encoding::*;
    for (input, encoding) in [
        (&b"<a/>"[..], Utf8),
        (b"\xEF\xBB\xBF<?xml version='1.0' encoding='latin1'?>", Utf8),
        (b"\xFF\xFE<\0", Utf16Le),
        (b"\xFE\xFF\0<", Utf16Be),
        (b"\0<\0?", Utf16Be),
        (b"\xFF\xFE\0\0", Other("UTF-32LE".into())),
        (
            b"<?xml version='1.0' encoding = \"ISO-8859-1\"?>",
            Other("ISO-8859-1".into()),
        ),
        (
            b"<?xml version='1.0' encoding='utf-16'?><a/>",
            Contradicted("utf-16".into()),
        ),
        (b"<?xml version='1.0'?><a encoding='x'/>", Utf8),
        (b"<?xml encoding='", Utf8),
    ] {
        assert_eq!(detect_encoding(input), encoding);
    }
}

#[test]
fn namespace_errors_do_not_end_the_parse() {
    use Code::*;
    for (input, output, code) in [
        ("<x:a y=\"1\"/>", "<x:a y=\"1\"/>", UndefinedNamespace),
        ("<a:b:c/>", "<a:b:c/>", QualifiedName),
        ("<a xmlns:x=\"\"/>", "<a/>", ReservedNamespace),
        ("<a xmlns:xmlns=\"u\"/>", "<a/>", ReservedNamespace),
        ("<a xmlns:xml=\"u\"/>", "<a/>", ReservedNamespace),
        (
            "<a xmlns:p=\"u\" xmlns:q=\"u\" p:k=\"1\" q:k=\"2\"/>",
            "<a xmlns:p=\"u\" xmlns:q=\"u\" p:k=\"1\" q:k=\"2\"/>",
            DuplicateExpandedName,
        ),
    ] {
        let parsed = parse(input);
        assert!(parsed.is_well_formed());
        assert_eq!(xml(&parsed.document), output);
        assert_eq!(codes(input), [code], "{input}");
        assert_eq!(parsed.errors[0].level, Level::Error);
    }
    let unresolved = parse("<x:a/>").document;
    let root = unresolved.first_child(NodeId::DOCUMENT).unwrap();
    assert_eq!(unresolved.node_name(root), Some(&b"x:a"[..]));
    assert_eq!(unresolved.namespace(root), None);
}

#[test]
fn definitions_end_with_their_element() {
    let input = "<a xmlns=\"1\"><b xmlns=\"2\"/><c/></a>";
    let document = well_formed(input);
    let href = |name: &[u8]| {
        let id = document
            .descendants(NodeId::DOCUMENT)
            .find(|&id| document.node_name(id) == Some(name))
            .unwrap();
        document.namespace(id).unwrap().href
    };
    assert_eq!((href(b"a"), href(b"b"), href(b"c")), ("1", "2", "1"));
}

#[test]
fn entities_are_expanded() {
    let body = |dtd: &str, content: &str| {
        let document = well_formed(&format!("<!DOCTYPE a [{dtd}]>{content}"));
        let root = document.element_children(NodeId::DOCUMENT).next().unwrap();
        let output = write(&document, root, Some(b"UTF-8"), b"", 0).unwrap();
        String::from_utf8(output.bytes).unwrap()
    };
    assert_eq!(
        body("<!ENTITY e 'x&#60;b/>&f;'><!ENTITY f 'y'>", "<a>1&e;2</a>"),
        "<a>1x<b/>y2</a>"
    );
    assert_eq!(
        body("<!ENTITY e 'x&#10;y\nz'>", "<a b='&e;&#10;'/>"),
        "<a b=\"x y z&#10;\"/>"
    );
    // XML 1.0, appendix D
    assert_eq!(
        body(
            "<!ENTITY example '<p>An ampersand (&#38;#38;) may be escaped &amp;amp;</p>'>",
            "<a>&example;</a>"
        ),
        "<a><p>An ampersand (&amp;) may be escaped &amp;amp;</p></a>"
    );
    assert_eq!(
        body("<!ENTITY % p \"<!ENTITY e 'v'>\"> %p;", "<a>&e;</a>"),
        "<a>v</a>"
    );
    // The first declaration counts.
    assert_eq!(
        body("<!ENTITY e '1'><!ENTITY e '2'>", "<a>&e;</a>"),
        "<a>1</a>"
    );
}

#[test]
fn entity_references_are_checked() {
    use Code::*;
    let failure = |dtd: &str, content: &str| {
        let (_, code) = failure(&format!("<!DOCTYPE a [{dtd}]>{content}"));
        code
    };
    assert_eq!(
        super::parse_tests::failure("<a>&nbsp;</a>").1,
        UndeclaredEntity
    );
    assert_eq!(failure("<!ENTITY e '&e;'>", "<a>&e;</a>"), EntityLoop);
    assert_eq!(
        failure("<!ENTITY e '&f;'><!ENTITY f '&e;'>", "<a b='&e;'/>"),
        EntityLoop
    );
    assert_eq!(
        failure("<!ENTITY e '<b>'>", "<a>&e;</b></a>"),
        EntityBoundary
    );
    assert_eq!(failure("<!ENTITY e '</a>'>", "<a>&e;"), TagMismatch);
    assert_eq!(
        failure("<!ENTITY e '&#60;'>", "<a b='&e;'/>"),
        LessThanInAttribute
    );
    assert_eq!(
        failure("<!ENTITY e SYSTEM 'x'>", "<a b='&e;'/>"),
        ExternalEntityInAttribute
    );
    assert_eq!(
        failure(
            "<!NOTATION n SYSTEM 'n'><!ENTITY e SYSTEM 'x' NDATA n>",
            "<a>&e;</a>"
        ),
        UnparsedEntity
    );
    assert_eq!(
        failure("<!ENTITY % p 'x'><!ENTITY e '%p;'>", "<a/>"),
        EntityValue
    );
}

#[test]
fn entities_that_were_not_loaded_stay_references() {
    for input in [
        "<!DOCTYPE a SYSTEM 'x.dtd'><a b='&foo;'>&nbsp;x</a>",
        "<!DOCTYPE a [<!ENTITY % p SYSTEM 'p'>%p;<!ENTITY nbsp 'n'>]><a b='&foo;'>&nbsp;x</a>",
    ] {
        let parsed = parse(input);
        assert!(parsed.is_well_formed(), "{input}");
        assert!(xml(&parsed.document).ends_with("<a b=\"\">&nbsp;x</a>"));
        assert!(parsed.errors.iter().all(|e| e.code == Code::UnloadedEntity));
    }
    let standalone = "<?xml version='1.0' standalone='yes'?><!DOCTYPE a SYSTEM 'x'><a>&n;</a>";
    assert_eq!(failure(standalone).1, Code::UndeclaredEntity);
}

#[test]
fn notes_in_entities_have_a_place_in_the_document() {
    let input = "<!DOCTYPE a [<!ENTITY % p '<!ENTITY a:b \"\">'>%p;<!ENTITY % q SYSTEM 'q'>%q;\
                 <!ENTITY e '\u{e9}\u{e9}\u{e9}\u{e9}'>]>\n<a>&e;&x;</a>";
    let errors = parse(input).errors;
    assert_eq!(errors[0].code, Code::Colon);
    assert_eq!(errors[0].line, 1);
    assert_eq!((errors[2].line, errors[2].column), (2, 4));
    let input = "<!DOCTYPE a SYSTEM 'x' [<!ENTITY e '\u{e9}\u{e9}<x:b/>&y;'>]>\n<a>&e;</a>";
    assert!(parse(input)
        .errors
        .iter()
        .all(|e| (e.line, e.column) == (2, 7)));
}

#[test]
fn expansion_is_limited() {
    let mut dtd = String::from("<!ENTITY e0 'ha'>");
    for n in 1..30 {
        dtd += &format!("<!ENTITY e{n} '&e{p};&e{p};'>", p = n - 1);
    }
    let bomb = format!("<!DOCTYPE a [{dtd}]><a>&e29;</a>");
    let attribute_bomb = format!("<!DOCTYPE a [{dtd}]><a b='&e29;'/>");
    let long = "x".repeat(100_000);
    let default_bomb = format!(
        "<!DOCTYPE a [<!ATTLIST b c CDATA '{long}'>]><a>{}</a>",
        "<b/>".repeat(100)
    );
    let mut chain = String::from("<!ENTITY e0 ''>");
    for n in 1..100_000 {
        chain += &format!("<!ENTITY e{n} '&e{};'>", n - 1);
        if cfg!(miri) && n == 100 {
            break;
        }
    }
    let deep = format!("<!DOCTYPE a [{chain}]><a b='&e99;'/>");
    if !cfg!(miri) {
        for input in [bomb, attribute_bomb, default_bomb] {
            assert_eq!(codes(&input), [Code::ResourceLimit]);
        }
    }
    assert_eq!(codes(&deep), [Code::ResourceLimit]);
}

#[test]
fn depth_is_limited() {
    if cfg!(miri) {
        return;
    }
    let nested = |depth| "<a>".repeat(depth) + &"</a>".repeat(depth);
    assert_eq!(codes(&nested(257)), []);
    assert_eq!(codes(&nested(258)), [Code::ResourceLimit]);
    let options = ParseOptions {
        huge: true,
        ..ParseOptions::default()
    };
    assert!(parse_document(Input::utf8(nested(2049).into()), options).is_well_formed());
}

#[test]
fn declared_attributes_have_defaults_and_types() {
    let document = well_formed(
        "<!DOCTYPE a [<!ATTLIST a d CDATA 'x  y' n NMTOKENS '  p   q ' xmlns:z CDATA 'u' e (f|g) #IMPLIED>\
         <!ATTLIST a d CDATA 'later'>]><a e=' f '><z:b/></a>",
    );
    assert!(xml(&document).ends_with("<a xmlns:z=\"u\" e=\"f\" d=\"x  y\" n=\"p q\"><z:b/></a>"));
}

#[test]
fn no_blanks_drops_space_between_elements() {
    let options = ParseOptions {
        no_blanks: true,
        ..ParseOptions::default()
    };
    for (input, output) in [
        ("<a> <b> </b> <c/> </a>", "<a><b> </b><c/></a>"),
        ("<a> <!--c--> <?p?> </a>", "<a><!--c--><?p?></a>"),
        ("<a> t <b/> t</a>", "<a> t <b/> t</a>"),
        ("<a>&#32;<b/></a>", "<a> <b/></a>"),
        ("<a> <![CDATA[x]]> </a>", "<a> <![CDATA[x]]> </a>"),
        (
            "<a><b xml:space=\"preserve\"> <c/> <d xml:space=\"default\"> <e/></d></b> </a>",
            "<a><b xml:space=\"preserve\"> <c/> <d xml:space=\"default\"><e/></d></b></a>",
        ),
    ] {
        let parsed = parse_document(Input::utf8(input.into()), options);
        assert_eq!(xml(&parsed.document), output);
    }
}

#[test]
fn a_parse_goes_on_where_a_step_ended() {
    let count = if cfg!(miri) { 50 } else { 10_000 };
    let input = format!("<a>{}</a>", "<b>text</b>".repeat(count));
    let mut parser = DocumentParser::new(Input::utf8(input.clone().into()), Default::default());
    assert!(parser.step());
    let parsed = parser.finish();
    assert_eq!(xml(&parsed.document), input);
}

#[test]
fn fragments_see_the_namespaces_of_their_context() {
    let mut document = well_formed("<a xmlns=\"u\" xmlns:p=\"v\"><b/></a>");
    let root = document.first_child(NodeId::DOCUMENT).unwrap();
    let mut parse = |input: &str| {
        let namespaces = namespaces_in_scope(&document, root);
        let input = Input::utf8(input.into());
        let (fragment, errors) =
            FragmentParser::new(input, namespaces, ParseOptions::default()).finish();
        let nodes = fragment.import(&mut document);
        document.check_invariants().unwrap();
        let hrefs: Vec<_> = nodes
            .iter()
            .map(|&id| document.namespace(id).map(|ns| ns.href.to_owned()))
            .collect();
        let codes: Vec<_> = errors.iter().map(|error| error.code).collect();
        (hrefs, codes)
    };
    assert_eq!(
        parse("text<p:c/><d/><!-- x -->"),
        (vec![None, Some("v".into()), Some("u".into()), None], vec![])
    );
    assert_eq!(parse(""), (vec![], vec![]));
    assert_eq!(
        parse("<c/></a>"),
        (vec![Some("u".into())], vec![Code::TagMismatch])
    );
    assert_eq!(
        parse("<c>x"),
        (vec![Some("u".into())], vec![Code::TagNotFinished])
    );
}

#[test]
fn removing_namespaces_leaves_local_names() {
    let mut document = well_formed("<a xmlns=\"u\" xmlns:p=\"v\" p:k=\"1\"><p:b/></a>");
    document.remove_namespaces();
    document.check_invariants().unwrap();
    assert_eq!(xml(&document), "<a k=\"1\"><b/></a>");
}

#[test]
fn elements_move_with_their_namespaces() {
    let source = well_formed("<x xmlns=\"u\" xmlns:p=\"v\"><y p:k=\"1\"/></x>");
    let mut target = well_formed("<z/>");
    let root = target.first_child(NodeId::DOCUMENT).unwrap();
    let y = source
        .descendants(NodeId::DOCUMENT)
        .find(|&id| source.node_name(id) == Some(b"y"))
        .unwrap();
    let copy = target
        .import(&source, y, crate::dom::CopyDepth::Deep)
        .unwrap();
    target.append_child(root, copy).unwrap();
    assert_eq!(
        xml(&target),
        "<z><y xmlns=\"u\" xmlns:p=\"v\" p:k=\"1\"/></z>"
    );
    assert!(matches!(target.node_kind(copy), NodeKind::Element(_)));
}

fn recovered(input: &[u8]) -> Parsed {
    let options = ParseOptions {
        recover: true,
        ..ParseOptions::default()
    };
    let input = Decoder::utf8().recovering().decode(input.to_vec(), true);
    let parsed = parse_document(input, options);
    parsed.document.check_invariants().unwrap();
    parsed
}

#[test]
fn recovery_goes_on_after_errors() {
    let parsed = recovered(b"<a>1 & 2 &x; <b c=1>3</a>\n<d>\xFF\x01\r\n</d></b>");
    assert!(!parsed.is_well_formed());
    let positions: Vec<_> = parsed
        .errors
        .iter()
        .map(|error| (error.code, error.line, error.column))
        .collect();
    assert_eq!(
        positions,
        [
            (Code::NameRequired, 1, 7),
            (Code::UndeclaredEntity, 1, 10),
            (Code::AttributeWithoutValue, 1, 19),
            (Code::SpaceRequired, 1, 19),
            (Code::DocumentEnd, 2, 1),
        ]
    );
}

#[test]
fn repairs_are_located_in_the_repaired_text() {
    let parsed = recovered(b"\xEF\xBB\xBF<a>\r\n\xFF\x01\r\n\x02</a>");
    let positions: Vec<_> = parsed
        .errors
        .iter()
        .map(|error| (error.code, error.line, error.column))
        .collect();
    assert_eq!(xml(&parsed.document), "<a>\n\u{FFFD}\n</a>");
    assert_eq!(
        positions,
        [
            (Code::InvalidEncoding, 2, 1),
            (Code::InvalidCharacter, 2, 2),
            (Code::InvalidCharacter, 3, 1),
        ]
    );
}

#[test]
fn recovery_stops_at_limits() {
    let deep = "<a>".repeat(300) + "1 & 2";
    let codes = |parsed: Parsed| parsed.errors.last().unwrap().code;
    assert_eq!(codes(recovered(deep.as_bytes())), Code::ResourceLimit);
    let input = b"<!DOCTYPE a [<!ENTITY e '&e;'>]><a>&e;<b/></a>";
    assert_eq!(codes(recovered(input)), Code::EntityLoop);
}

#[test]
fn a_declaration_without_an_end_is_no_document() {
    for input in [
        "<?xml version=\"1 \u{e9}",
        "<?xml",
        "<?xml ",
        "<?xml version='1.0\u{e9}",
    ] {
        assert!(!recovered(input.as_bytes()).is_well_formed(), "{input}");
    }
}

#[test]
fn recovery_keeps_every_cdata_end_in_text() {
    let options = ParseOptions {
        recover: true,
        ..ParseOptions::default()
    };
    let input = Input::utf8(b"<a>x]]>]]>y]]]>\n]]<b/>]]></a>".to_vec());
    let parsed = parse_document(input, options);
    let lines: Vec<_> = parsed.errors.iter().map(|error| error.column).collect();
    assert_eq!(lines, [5, 8, 13, 7]);
    let root = parsed.document.first_child(NodeId::DOCUMENT).unwrap();
    let text = parsed.document.content(root).unwrap();
    assert_eq!(text, b"x]]>]]>y]]]>\n]]]]>");
}
