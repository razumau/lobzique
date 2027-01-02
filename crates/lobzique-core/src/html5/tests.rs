use super::*;
use crate::dom::{Document, DocumentKind, NamespaceRef, NodeId, NodeKind};

fn parse(input: &str) -> Document {
    let (document, _) = parse_document(input.as_bytes(), &Options::default()).unwrap();
    document.check_invariants().unwrap();
    document
}

fn html(document: &Document, id: NodeId) -> String {
    String::from_utf8(serialize(document, id, false, false)).unwrap()
}

fn fragment(input: &str, context: &Context) -> (Document, NodeId) {
    let mut document = Document::new(DocumentKind::Html);
    let fragment = document.create_fragment();
    parse_fragment(
        &mut document,
        fragment,
        input.as_bytes(),
        context,
        &Options::default(),
    )
    .unwrap();
    document.check_invariants().unwrap();
    (document, fragment)
}

fn find(document: &Document, local: &str) -> NodeId {
    document
        .descendants(NodeId::DOCUMENT)
        .find(
            |&id| matches!(document.node_kind(id), NodeKind::Element(e) if &*e.name.local == local),
        )
        .unwrap()
}

#[test]
fn documents_round_trip() {
    let input = "<!DOCTYPE html><html><head><title>t</title></head>\
                 <body><p class=\"a\">x &amp; y<br>z</p></body></html>";
    assert_eq!(html(&parse(input), NodeId::DOCUMENT), input);
}

#[test]
fn the_doctype_is_the_first_child_wherever_it_was() {
    let document = parse("<!--c--><!DOCTYPE html>");
    assert_eq!(
        html(&document, NodeId::DOCUMENT),
        "<!DOCTYPE html><!--c--><html><head></head><body></body></html>"
    );
}

#[test]
fn adjacent_text_is_one_node() {
    let document = parse("<table>a<tr>b</tr>c</table>");
    let body = find(&document, "body");
    let first = document.first_child(body).unwrap();
    assert!(matches!(document.node_kind(first), NodeKind::Text(t) if t == b"abc"));
}

#[test]
fn template_contents_are_its_children() {
    let document = parse("<template><p>x</p></template>");
    let template = find(&document, "template");
    assert_eq!(html(&document, template), "<template><p>x</p></template>");
}

#[test]
fn foreign_elements_have_gumbos_prefixes() {
    let document = parse("<svg xlink:href=x xmlns:xlink=y><foreignObject/></svg><math></math>");
    let svg = find(&document, "svg");
    assert_eq!(
        document.namespace(svg),
        Some(NamespaceRef {
            prefix: Some("svg"),
            href: "http://www.w3.org/2000/svg"
        })
    );
    let prefixes: Vec<_> = document
        .attributes(svg)
        .iter()
        .map(|&a| document.namespace(a).unwrap().prefix)
        .collect();
    assert_eq!(prefixes, [Some("xlink"), Some("xmlns")]);
    assert_eq!(
        document.namespace(find(&document, "math")).unwrap().prefix,
        Some("math")
    );
    assert_eq!(document.namespace(find(&document, "body")), None);
    assert_eq!(
        html(&document, svg),
        "<svg xlink:href=\"x\" xmlns:xlink=\"y\"><foreignObject></foreignObject></svg>"
    );
}

#[test]
fn escaping_follows_nokogiri() {
    let document = parse("<p title='\"&<>\u{a0}'>&lt;&gt;&amp;\"\u{a0}</p><script>a<b</script>");
    let body = find(&document, "body");
    assert_eq!(
        html(&document, body),
        "<body><p title=\"&quot;&amp;&lt;&gt;&nbsp;\">&lt;&gt;&amp;\"&nbsp;</p><script>a<b</script></body>"
    );
}

#[test]
fn preserve_newline_doubles_a_leading_newline() {
    let document = parse("<pre>\n\nx</pre>");
    let pre = find(&document, "pre");
    assert!(prepend_newline(&document, pre));
    assert_eq!(html(&document, pre), "<pre>\nx</pre>");
    assert_eq!(serialize(&document, pre, true, false), b"<pre>\n\nx</pre>");
}

#[test]
fn noscript_is_markup_unless_asked() {
    let document = parse("<body><noscript><p>x</p></noscript>");
    assert!(matches!(
        document.node_kind(document.first_child(find(&document, "noscript")).unwrap()),
        NodeKind::Element(_)
    ));
}

#[test]
fn noscript_text_is_escaped_unless_scripting_is_enabled() {
    let options = Options {
        parse_noscript_content_as_text: true,
        ..Options::default()
    };
    let input = b"<body><noscript><p>&lt;</p></noscript>";
    let (document, _) = parse_document(input, &options).unwrap();
    let noscript = find(&document, "noscript");
    assert_eq!(
        serialize(&document, noscript, false, true),
        b"<noscript><p>&lt;</p></noscript>"
    );
    assert_eq!(
        serialize(&document, noscript, false, false),
        b"<noscript>&lt;p&gt;&amp;lt;&lt;/p&gt;</noscript>"
    );
}

#[test]
fn a_leading_bom_is_dropped_unless_kept() {
    let input = "\u{FEFF}\u{FEFF}x";
    let body = |document: &Document| html(document, find(document, "body"));
    assert_eq!(body(&parse(input)), "<body>\u{FEFF}x</body>");
    let options = Options {
        keep_bom: true,
        ..Options::default()
    };
    let (document, _) = parse_document(input.as_bytes(), &options).unwrap();
    assert_eq!(body(&document), "<body>\u{FEFF}\u{FEFF}x</body>");

    let context = Context::new(ContextNamespace::Html, "body");
    let (document, root) = fragment(input, &context);
    assert_eq!(html(&document, root), "\u{FEFF}x");
    let mut document = Document::new(DocumentKind::Html);
    let root = document.create_fragment();
    parse_fragment(&mut document, root, input.as_bytes(), &context, &options).unwrap();
    assert_eq!(html(&document, root), input);
}

#[test]
fn fragments_parse_in_their_context() {
    let (document, root) = fragment("<td>x</td>", &Context::new(ContextNamespace::Html, "TR"));
    assert_eq!(html(&document, root), "<td>x</td>");
    let (document, root) = fragment("<td>x</td>", &Context::new(ContextNamespace::Html, "body"));
    assert_eq!(html(&document, root), "x");
    let (document, root) = fragment("<p>x", &Context::new(ContextNamespace::Svg, "svg"));
    assert_eq!(
        document.namespace(document.first_child(root).unwrap()),
        None
    );
    assert_eq!(html(&document, root), "<p>x</p>");
}

#[test]
fn parsing_in_context_leaves_each_node_unlinked() {
    let mut document = Document::new(DocumentKind::Html);
    let context = Context::new(ContextNamespace::Html, "div");
    let (nodes, _) = parse_in_context(
        &mut document,
        b"<p>a</p>b<svg/>",
        &context,
        &Options::default(),
    )
    .unwrap();
    document.check_invariants().unwrap();
    let parts: Vec<_> = nodes.iter().map(|&id| html(&document, id)).collect();
    assert_eq!(parts, ["<p>a</p>", "b", "<svg></svg>"]);
    for &id in &nodes {
        assert_eq!(document.parent(id), None);
        assert_eq!(document.previous_sibling(id), None);
        assert_eq!(document.next_sibling(id), None);
    }
    assert!(document
        .namespace_definitions(nodes[2])
        .iter()
        .any(|ns| ns.prefix.as_deref() == Some("svg")));
}

#[test]
fn parsing_in_context_adds_only_what_it_returns() {
    let mut document = Document::new(DocumentKind::Html);
    let context = Context::new(ContextNamespace::Html, "div").with_form_ancestor(true);
    let before = document.node_ids().len();
    let (nodes, _) = parse_in_context(
        &mut document,
        b"<html lang=en><p>a</p>",
        &context,
        &Options::default(),
    )
    .unwrap();
    // the p and its text
    assert_eq!(document.node_ids().len(), before + 2);
    assert_eq!(html(&document, nodes[0]), "<p>a</p>");

    let options = Options {
        max_tree_depth: Some(1),
        ..Options::default()
    };
    let error = parse_in_context(&mut document, b"<p><b>c</b></p>", &context, &options);
    assert_eq!(error.unwrap_err(), LimitError::TreeTooDeep);
    assert_eq!(document.node_ids().len(), before + 2);
    document.check_invariants().unwrap();
}

/// Parses `input` in the context `Context::for_node` finds for the first
/// `local` element of `page`, or for the document if `local` is empty.
fn in_context_of(page: &str, local: &str, parsed: bool, input: &str) -> (Document, Vec<NodeId>) {
    let mut document = parse(page);
    let node = if local.is_empty() {
        NodeId::DOCUMENT
    } else {
        find(&document, local)
    };
    let context = Context::for_node(&document, node, parsed);
    let (nodes, _) = parse_in_context(
        &mut document,
        input.as_bytes(),
        &context,
        &Options::default(),
    )
    .unwrap();
    document.check_invariants().unwrap();
    (document, nodes)
}

#[test]
fn a_nodes_context_is_the_nearest_element() {
    let (document, nodes) = in_context_of("<table><tr><td>", "tr", true, "<td>x</td>");
    assert_eq!(html(&document, nodes[0]), "<td>x</td>");
    let (_, nodes) = in_context_of("<form><div>", "div", true, "<form></form>");
    assert!(nodes.is_empty());
    let (document, nodes) = in_context_of("<svg><g>", "g", true, "<p>x");
    assert_eq!(document.namespace(nodes[0]), None);
    let page = "<math><annotation-xml encoding=text/html><mi>";
    let (document, nodes) = in_context_of(page, "annotation-xml", true, "<x>");
    assert_eq!(document.namespace(nodes[0]), None);
    let page = "<math><annotation-xml><mi>";
    let (document, nodes) = in_context_of(page, "annotation-xml", true, "<x>");
    assert_eq!(document.namespace(nodes[0]).unwrap().prefix, Some("math"));
}

#[test]
fn a_nodes_context_takes_the_quirks_mode_of_a_parsed_document() {
    let (document, nodes) = in_context_of("<p>", "", true, "<p><table>");
    assert_eq!(html(&document, nodes[0]), "<p><table></table></p>");
    let (document, nodes) = in_context_of("<p>", "", false, "<p><table>");
    assert_eq!(html(&document, nodes[0]), "<p></p>");
    let (document, nodes) = in_context_of("<!DOCTYPE html>", "body", true, "<p><table>");
    assert_eq!(html(&document, nodes[0]), "<p></p>");
}

#[test]
fn a_form_ancestor_drops_nested_forms() {
    let body = Context::new(ContextNamespace::Html, "body");
    let (document, root) = fragment("<form></form>", &body.clone().with_form_ancestor(true));
    assert_eq!(html(&document, root), "");
    let (document, root) = fragment("<form></form>", &body);
    assert_eq!(html(&document, root), "<form></form>");
}

#[test]
fn quirks_mode_comes_from_the_doctype() {
    assert_eq!(
        quirks_mode_for_doctype(Some(b"html"), None, None),
        QuirksMode::NoQuirks
    );
    assert_eq!(
        quirks_mode_for_doctype(None, None, None),
        QuirksMode::Quirks
    );
    let public = b"-//W3C//DTD HTML 4.01 Transitional//EN";
    assert_eq!(
        quirks_mode_for_doctype(Some(b"html"), Some(public), Some(b"x")),
        QuirksMode::LimitedQuirks
    );
    let (_, parsed) = parse_document(b"<p>", &Options::default()).unwrap();
    assert_eq!(parsed.quirks_mode, QuirksMode::Quirks);
}

#[test]
fn fragments_report_their_contexts_quirks_mode() {
    let mut document = Document::new(DocumentKind::Html);
    let root = document.create_fragment();
    let context = Context::new(ContextNamespace::Html, "body").with_quirks_mode(QuirksMode::Quirks);
    let parsed = parse_fragment(
        &mut document,
        root,
        b"<p><table>",
        &context,
        &Options::default(),
    )
    .unwrap();
    assert_eq!(parsed.quirks_mode, QuirksMode::Quirks);
    assert_eq!(html(&document, root), "<p><table></table></p>");
}

#[test]
fn cdata_sections_are_text() {
    let svg = |input: &str| {
        let document = parse(input);
        html(&document, find(&document, "svg"))
    };
    assert_eq!(svg("<svg><![CDATA[a<b]]></svg>"), "<svg>a&lt;b</svg>");
    assert_eq!(svg("<svg>a<![CDATA[b]]> </svg>"), "<svg>ab </svg>");
    assert_eq!(
        svg("<svg><![CDATA[a\0b]]>\0</svg>"),
        "<svg>a\u{fffd}b\u{fffd}</svg>"
    );
    // Escaped text beside a section stays escaped
    assert_eq!(
        svg("<svg>]]&gt;&lt;img onerror=alert(1)&gt;<![CDATA[x]]></svg>"),
        "<svg>]]&gt;&lt;img onerror=alert(1)&gt;x</svg>"
    );
    let document = parse("<svg>a<![CDATA[b]]>c</svg>");
    assert_eq!(document.children(find(&document, "svg")).count(), 1);
    // Not a section: a bogus comment
    assert_eq!(
        svg("<svg><![CDATB[a]]></svg>"),
        "<svg><!--[CDATB[a]]--></svg>"
    );
}

#[test]
fn depth_counts_open_elements() {
    let options = |depth| Options {
        max_tree_depth: Some(depth),
        ..Options::default()
    };
    // html, body and two divs; the br is never open
    let input = b"<div><div><br>";
    assert!(parse_document(input, &options(4)).is_ok());
    assert_eq!(
        parse_document(input, &options(3)).err(),
        Some(LimitError::TreeTooDeep)
    );
    let mut document = Document::new(DocumentKind::Html);
    let root = document.create_fragment();
    let body = Context::new(ContextNamespace::Html, "body");
    assert!(parse_fragment(&mut document, root, b"<div><div>", &body, &options(2)).is_ok());
    assert_eq!(
        parse_fragment(&mut document, root, b"<div><div>", &body, &options(1)).err(),
        Some(LimitError::TreeTooDeep)
    );
}

#[test]
fn deep_trees_cost_no_stack() {
    // Deeper input is slow, not dangerous: the scope checks of html5ever walk
    // the stack of open elements, so time grows with the square of the depth.
    // Miri would take hours at full depth.
    let depth = if cfg!(miri) { 100 } else { 5_000 };
    let parse_and_serialize = move || {
        let input = "<div>".repeat(depth);
        let (document, _) = parse_document(input.as_bytes(), &Options::default()).unwrap();
        serialize(&document, NodeId::DOCUMENT, false, false).len()
    };
    let small_stack = std::thread::Builder::new().stack_size(256 * 1024);
    let length = small_stack
        .spawn(parse_and_serialize)
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(length, 11 * depth + 39);
}

#[test]
fn attributes_are_counted_without_duplicates() {
    let options = Options {
        max_attributes: Some(2),
        ..Options::default()
    };
    assert!(parse_document(b"<p a b a b>", &options).is_ok());
    assert_eq!(
        parse_document(b"</p a b c>", &options).err(),
        Some(LimitError::TooManyAttributes)
    );
}

#[test]
fn errors_stop_at_the_limit() {
    let options = |max_errors| Options {
        max_errors,
        ..Options::default()
    };
    let input = b"<p>\n</b></i></u>";
    let (_, parsed) = parse_document(input, &options(Some(0))).unwrap();
    assert!(parsed.errors.is_empty());
    let (_, parsed) = parse_document(input, &options(Some(2))).unwrap();
    assert_eq!(parsed.errors.len(), 2);
    let (_, parsed) = parse_document(input, &options(None)).unwrap();
    assert!(parsed.errors.len() > 2);
    assert_eq!(parsed.errors.last().unwrap().line, 2);
}

#[test]
fn invalid_utf8_is_replaced() {
    let (document, _) = parse_document(b"<p>\xff</p>", &Options::default()).unwrap();
    assert_eq!(
        document.content(find(&document, "p")).unwrap(),
        "\u{fffd}".as_bytes()
    );
}

fn definitions(document: &Document, id: NodeId) -> Vec<&str> {
    document
        .namespace_definitions(id)
        .iter()
        .map(|definition| NamespaceRef::from(definition).prefix.unwrap())
        .collect()
}

#[test]
fn foreign_namespaces_are_defined_on_the_html_element() {
    let document = parse(
        "<p><svg xmlns=\"http://www.w3.org/2000/svg\"><a xlink:href=x xml:lang=en/></svg><math></math>",
    );
    let html = find(&document, "html");
    assert_eq!(
        definitions(&document, html),
        ["svg", "xmlns", "xlink", "math"]
    );
    assert!(definitions(&document, find(&document, "svg")).is_empty());
    assert!(definitions(&parse("<p>"), NodeId::DOCUMENT).is_empty());
}

#[test]
fn fragment_namespaces_are_defined_on_each_top_level_element() {
    let context = Context::new(ContextNamespace::Html, "body");
    let (document, fragment) = fragment("<div><svg/></div>text<math/><p></p>", &context);
    let elements: Vec<_> = document.element_children(fragment).collect();
    let defined: Vec<_> = elements
        .iter()
        .map(|&element| definitions(&document, element))
        .collect();
    assert_eq!(defined, [vec!["svg"], vec!["math"], vec![]]);
}

#[test]
fn fragments_in_xml_documents_have_no_namespace() {
    let mut document = Document::new(DocumentKind::Xml);
    let fragment = document.create_fragment();
    let context = Context::new(ContextNamespace::Html, "body");
    parse_fragment(
        &mut document,
        fragment,
        b"<p>a<svg></svg></p>",
        &context,
        &Options::default(),
    )
    .unwrap();
    document.check_invariants().unwrap();
    let p = document.first_child(fragment).unwrap();
    let svg = document.last_child(p).unwrap();
    let namespace = |document: &Document, id| match document.node_kind(id) {
        NodeKind::Element(element) => element.name.ns.clone(),
        _ => unreachable!(),
    };
    assert_eq!(
        (namespace(&document, p), namespace(&document, svg)),
        (ns!(), ns!(svg))
    );
    assert_eq!(html(&document, fragment), "<p>a<svg></svg></p>");

    // A parse renames only what it made
    let html_p = document.create_element(QualName::new(
        None,
        ns!(html),
        crate::dom::LocalName::from("p"),
    ));
    parse_fragment(
        &mut document,
        fragment,
        b"<i></i>",
        &context,
        &Options::default(),
    )
    .unwrap();
    let i = document.last_child(fragment).unwrap();
    assert_eq!(namespace(&document, html_p), ns!(html));
    assert_eq!(namespace(&document, i), ns!());
}

#[test]
fn parsers_go_a_chunk_at_a_time() {
    let count = if cfg!(miri) { 100 } else { 17_000 };
    let input = "<p>chunk".repeat(count);
    let mut parser = DocumentParser::new(input.clone().into_bytes(), &Options::default());
    let mut steps = 0;
    while parser.step() {
        steps += 1;
    }
    assert_eq!(steps, input.len().div_ceil(parse::CHUNK));
    let (document, _) = parser.finish().unwrap();
    assert_eq!(
        html(&document, NodeId::DOCUMENT),
        html(&parse(&input), NodeId::DOCUMENT)
    );

    let body = Context::new(ContextNamespace::Html, "body");
    let mut parser = FragmentParser::new(input.into_bytes(), &body, &Options::default());
    assert!(parser.step());
    let mut document = Document::new(DocumentKind::Html);
    let root = document.create_fragment();
    parser.finish().unwrap().append_to(&mut document, root);
    assert_eq!(document.children(root).count(), count);
}

#[test]
#[cfg_attr(miri, ignore = "clones 32 MiB")]
fn cloned_formatting_elements_are_limited() {
    let options = |max_tree_depth| Options {
        max_tree_depth,
        ..Options::default()
    };
    let class = "y".repeat(100_000);
    let input = |tags: &str, count| format!("<p>{tags}{}", "<p>x".repeat(count)).into_bytes();
    let bold = format!("<b class={class}>");
    let error = |input: &[u8]| parse_document(input, &options(Some(400))).err();
    assert_eq!(error(&input(&bold, 400)), None);
    assert_eq!(error(&input(&bold, 600)), Some(LimitError::TooManyClones));
    assert!(parse_document(&input(&bold, 600), &options(None)).is_ok());

    // The elements of tags are not clones.
    let tags = format!("{bold}</b>").repeat(600);
    assert_eq!(error(tags.as_bytes()), None);
}

#[test]
fn parsers_stop_stepping_past_a_limit() {
    let options = Options {
        max_tree_depth: Some(10),
        ..Options::default()
    };
    let input = format!(
        "{}{}",
        "<div>".repeat(11),
        "<p>".repeat(if cfg!(miri) { 300 } else { 30_000 })
    );
    let mut parser = DocumentParser::new(input.into_bytes(), &options);
    assert!(parser.step());
    assert!(!parser.step());
    assert_eq!(parser.finish().err(), Some(LimitError::TreeTooDeep));
}

/// The contents of each `<selectedcontent>` in `input`, which goes after
/// `<button><selectedcontent></button>` in a select with `attributes`.
fn selected_content(attributes: &str, options: &str) -> String {
    let document = parse(&format!(
        "<select {attributes}><button><selectedcontent></button>{options}</select>"
    ));
    inner_html(&document, find(&document, "selectedcontent"))
}

fn inner_html(document: &Document, id: NodeId) -> String {
    document.children(id).map(|id| html(document, id)).collect()
}

fn body(input: &str) -> String {
    let document = parse(input);
    inner_html(&document, find(&document, "body"))
}

/// The first four are webkit02.dat#45 to #48 in wpt-parsing.
#[test]
fn selectedcontent_gets_the_selected_option() {
    for (options, expected) in [
        ("<option>X", "X"),
        ("<option>x<i>i<b>ib</i>b", "x<i>i<b>ib</b></i><b>b</b>"),
        ("<option>X<option>Y", "X"),
        ("<option>X<option selected>Y", "Y"),
        ("<option selected>X<option selected>Y<option>Z", "Y"),
        ("<option disabled>X<option>Y", "Y"),
        ("<option disabled selected>X<option>Y", "X"),
        ("<optgroup disabled><option>X</optgroup><option>Y", "Y"),
        ("<optgroup><option>X</optgroup><option>Y", "X"),
        ("<datalist><option>X</datalist><option>Y", "Y"),
        ("<template><option selected>X</template><option>Y", "Y"),
        ("<option id=a class=b>X", "X"),
        ("<option>", ""),
        ("", ""),
    ] {
        assert_eq!(selected_content("", options), expected, "{options}");
    }
}

#[test]
fn a_select_with_a_display_size_has_no_default_option() {
    for (attributes, expected) in [
        ("size=1", "X"),
        ("size=' +01px'", "X"),
        ("size=x", "X"),
        ("size=-4", "X"),
        ("size=4", ""),
        ("size=0", ""),
    ] {
        assert_eq!(
            selected_content(attributes, "<option>X"),
            expected,
            "{attributes}"
        );
    }
    assert_eq!(
        selected_content("size=4", "<option>X<option selected>Y"),
        "Y"
    );
}

#[test]
fn selectedcontent_of_a_multiple_select_gets_every_option() {
    assert_eq!(
        selected_content(
            "multiple",
            "<option id=x>X<script>1</script><optgroup><option selected>Y"
        ),
        "<option id=\"x\">X</option><option selected=\"\">Y</option>"
    );
}

#[test]
fn selectedcontent_leaves_out_scripts_and_embedded_content() {
    assert_eq!(
        selected_content(
            "",
            "<option><script>1</script>a<p><iframe></iframe>b<object>c</object><embed><i>d</i></p>\
             <svg><script>2</script><g></g></svg>"
        ),
        "a<p>b<i>d</i></p><svg><g></g></svg>"
    );
}

#[test]
fn every_selectedcontent_is_filled_unless_nested() {
    assert_eq!(
        body(
            "<select><selectedcontent>old</selectedcontent><option>X</option>\
             <div><selectedcontent></selectedcontent></div></select>"
        ),
        "<select><selectedcontent>X</selectedcontent><option>X</option>\
         <div><selectedcontent>X</selectedcontent></div></select>"
    );
    let unfilled = "<select><option>X<selectedcontent></selectedcontent></option></select>\
                    <selectedcontent></selectedcontent>";
    assert_eq!(body(unfilled), unfilled);
    let template = "<p></p><template><select><selectedcontent></selectedcontent><option>X</option></select></template>";
    assert_eq!(
        body(template),
        template.replace("<selectedcontent>", "<selectedcontent>X")
    );
}

#[test]
fn filling_selectedcontent_again_changes_nothing() {
    for attributes in ["", " multiple"] {
        let once = body(&format!(
            "<select{attributes}><button><selectedcontent></button><option>a<b>b</b><option selected>c"
        ));
        assert_eq!(body(&once), once);
    }
}

#[test]
fn selectedcontent_in_fragments_has_namespaces_on_the_top_level_node() {
    let input = "<select><button><selectedcontent></selectedcontent></button>\
                 <option><svg></svg></option></select>";
    let definitions = |document: &Document| -> Vec<usize> {
        let elements = document
            .node_ids()
            .filter(|&id| matches!(document.node_kind(id), NodeKind::Element(_)));
        elements
            .map(|id| document.namespace_definitions(id).len())
            .filter(|&count| count > 0)
            .collect()
    };
    assert_eq!(definitions(&parse(input)), [1]);

    let (document, root) = fragment(input, &Context::new(ContextNamespace::Html, "body"));
    assert_eq!(
        html(&document, root),
        input.replace("<selectedcontent>", "<selectedcontent><svg></svg>")
    );
    assert_eq!(definitions(&document), [1]);
}

#[test]
fn copies_in_selectedcontent_are_limited() {
    let options = |max_tree_depth| Options {
        max_tree_depth,
        ..Options::default()
    };
    // html, body, select, div, selectedcontent, i, b: the copy is a level deeper.
    let deep = b"<select><div><selectedcontent></selectedcontent></div><option><i><b>x<br>";
    let error = |input: &[u8], max| parse_document(input, &options(max)).err();
    assert_eq!(error(deep, Some(7)), None);
    assert_eq!(error(deep, Some(6)), Some(LimitError::TreeTooDeep));
}

#[test]
#[cfg_attr(miri, ignore = "copies 32 MiB")]
fn many_selectedcontents_are_limited() {
    let options = Options {
        max_tree_depth: Some(400),
        ..Options::default()
    };
    let wide = format!(
        "<select>{}<option>{}",
        "<selectedcontent></selectedcontent>".repeat(1000),
        "x".repeat(100_000)
    );
    assert_eq!(
        parse_document(wide.as_bytes(), &options).err(),
        Some(LimitError::TooManyClones)
    );
}
