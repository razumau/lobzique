use super::{
    canonicalize, namespace_axis, parse_document, C14nError, C14nMode, C14nOptions, C14nSubset,
    Input, NodeSubset, ParseOptions,
};
use crate::dom::{Document, NodeId, NodeKind};
use C14nMode::{Exclusive1_0, Inclusive1_0, Inclusive1_1};

fn parse(input: &str) -> Document {
    let parsed = parse_document(Input::utf8(input.into()), ParseOptions::default());
    assert!(parsed.is_well_formed(), "{:?}", parsed.errors);
    parsed.document
}

fn find(document: &Document, local: &str) -> NodeId {
    document
        .descendants(NodeId::DOCUMENT)
        .find(
            |&id| matches!(document.node_kind(id), NodeKind::Element(e) if &*e.name.local == local),
        )
        .unwrap()
}

fn options(mode: C14nMode, prefixes: &[&str]) -> C14nOptions {
    C14nOptions {
        mode,
        inclusive_prefixes: prefixes.iter().map(|&prefix| prefix.into()).collect(),
        with_comments: true,
    }
}

fn write(document: &Document, subset: C14nSubset<'_>, options: &C14nOptions) -> String {
    String::from_utf8(canonicalize(document, subset, options).unwrap()).unwrap()
}

fn subtree(input: &str, local: &str, mode: C14nMode, prefixes: &[&str]) -> String {
    let document = parse(input);
    let root = C14nSubset::Tree(find(&document, local));
    write(&document, root, &options(mode, prefixes))
}

/// Everything but the named elements. Their attributes and namespaces are left
/// out too.
fn without(input: &str, omitted: &[&str], mode: C14nMode) -> String {
    let document = parse(input);
    let mut nodes = NodeSubset::default();
    for id in document.descendants(NodeId::DOCUMENT) {
        match document.node_kind(id) {
            NodeKind::Element(element) if omitted.contains(&&*element.name.local) => {
                for namespace in namespace_axis(&document, id) {
                    nodes.hide_namespace(id, namespace.prefix);
                }
            }
            _ => {
                nodes.insert(id);
                document
                    .attributes(id)
                    .iter()
                    .for_each(|&attribute| nodes.insert(attribute));
            }
        }
    }
    write(&document, C14nSubset::Nodes(&nodes), &options(mode, &[]))
}

#[test]
fn characters_are_escaped_by_context() {
    let input = "<!DOCTYPE a [<!ENTITY e '<!--&#13;-->'>]>\
        <a b='&amp;&lt;>&quot;&apos;&#9;&#10;&#13;'>&amp;&lt;&gt;\"'\t\n&#13;<![CDATA[<&>]]>&e;</a>";
    let expected = "<a b=\"&amp;&lt;>&quot;'&#x9;&#xA;&#xD;\">\
        &amp;&lt;&gt;\"'\t\n&#xD;&lt;&amp;&gt;<!--&#xD;--></a>";
    for mode in [Inclusive1_0, Exclusive1_0, Inclusive1_1] {
        let document = parse(input);
        let all = write(&document, C14nSubset::Document, &options(mode, &[]));
        assert_eq!(all, expected);
    }
}

#[test]
fn line_feeds_go_around_the_document_element_only() {
    let document = parse("<?a b?><!--c--><r><!--d--><?e?></r><!--f--><?g?>");
    let all = write(&document, C14nSubset::Document, &options(Inclusive1_0, &[]));
    assert_eq!(
        all,
        "<?a b?>\n<!--c-->\n<r><!--d--><?e?></r>\n<!--f-->\n<?g?>"
    );
    let last = document.last_child(NodeId::DOCUMENT).unwrap();
    let inner = document.first_child(find(&document, "r")).unwrap();
    for (node, expected) in [(last, "\n<?g?>"), (inner, "<!--d-->")] {
        let written = write(
            &document,
            C14nSubset::Tree(node),
            &options(Inclusive1_0, &[]),
        );
        assert_eq!(written, expected);
    }
}

#[test]
fn a_subtree_takes_its_context_only_in_the_inclusive_modes() {
    let input = "<a xmlns='u:d' xmlns:p='u:p' xmlns:q='u:q' xml:lang='en' xml:id='i'>\
        <p:b q:z='1' y='2'><c xmlns=''/></p:b></a>";
    let inclusive = |attributes: &str| {
        format!(
            "<p:b xmlns=\"u:d\" xmlns:p=\"u:p\" xmlns:q=\"u:q\" y=\"2\" {attributes} q:z=\"1\">\
            <c xmlns=\"\"></c></p:b>"
        )
    };
    assert_eq!(
        subtree(input, "b", Inclusive1_0, &[]),
        inclusive("xml:id=\"i\" xml:lang=\"en\"")
    );
    assert_eq!(
        subtree(input, "b", Inclusive1_1, &[]),
        inclusive("xml:lang=\"en\"")
    );
    assert_eq!(
        subtree(input, "b", Exclusive1_0, &[]),
        "<p:b xmlns:p=\"u:p\" xmlns:q=\"u:q\" y=\"2\" q:z=\"1\"><c></c></p:b>"
    );
    assert_eq!(
        subtree(input, "b", Exclusive1_0, &["#default"]),
        "<p:b xmlns=\"u:d\" xmlns:p=\"u:p\" xmlns:q=\"u:q\" y=\"2\" q:z=\"1\"><c xmlns=\"\"></c></p:b>"
    );
}

#[test]
fn an_exclusive_namespace_is_written_where_it_is_used() {
    let input = "<a xmlns:p='u:1' xmlns:q='u:q'><p:b/><b xmlns:p='u:2'><p:c><p:d/></p:c></b></a>";
    assert_eq!(
        subtree(input, "a", Exclusive1_0, &[]),
        "<a><p:b xmlns:p=\"u:1\"></p:b><b><p:c xmlns:p=\"u:2\"><p:d></p:d></p:c></b></a>"
    );
    assert_eq!(
        subtree(input, "a", Exclusive1_0, &["p", "missing"]),
        "<a xmlns:p=\"u:1\"><p:b></p:b><b xmlns:p=\"u:2\"><p:c><p:d></p:d></p:c></b></a>"
    );
}

#[test]
fn a_superfluous_definition_is_dropped() {
    let input = "<a xmlns='u:d' xmlns:p='u:p'><b xmlns='u:d' xmlns:p='u:p'/><c xmlns=''><d xmlns=''/></c></a>";
    assert_eq!(
        subtree(input, "a", Inclusive1_0, &[]),
        "<a xmlns=\"u:d\" xmlns:p=\"u:p\"><b></b><c xmlns=\"\"><d></d></c></a>"
    );
}

#[test]
fn omitted_elements_leave_their_context_to_the_elements_below() {
    let input = "<a xml:lang='en'><b xmlns='u:d' xmlns:p='u:p' xml:space='preserve'><c/></b></a>";
    assert_eq!(
        without(input, &["b"], Inclusive1_0),
        "<a xml:lang=\"en\"><c xmlns=\"u:d\" xmlns:p=\"u:p\" xml:lang=\"en\" xml:space=\"preserve\"></c></a>"
    );
    assert_eq!(
        without(input, &["b"], Exclusive1_0),
        "<a xml:lang=\"en\"><c xmlns=\"u:d\"></c></a>"
    );
}

#[test]
fn canonical_xml_1_1_joins_the_bases_of_omitted_elements() {
    let input =
        "<a xml:base='foo/bar'><b xml:base='..'><c xml:base='..'><d xml:base='x'/></c></b></a>";
    assert_eq!(
        without(input, &["b", "c"], Inclusive1_1),
        "<a xml:base=\"foo/bar\"><d xml:base=\"../../x\"></d></a>"
    );
    // foo/ and one of the two .. cancel out.
    assert_eq!(
        subtree(input, "d", Inclusive1_1, &[]),
        "<d xml:base=\"../x\"></d>"
    );
    assert_eq!(
        subtree(input, "d", Inclusive1_0, &[]),
        "<d xml:base=\"x\"></d>"
    );
    let kept = "<a><b xml:base=''/></a>";
    assert_eq!(
        subtree(kept, "b", Inclusive1_1, &[]),
        "<b xml:base=\"\"></b>"
    );
    let emptied = "<a xml:base='b/'><b xml:base='..'/></a>";
    assert_eq!(subtree(emptied, "b", Inclusive1_1, &[]), "<b></b>");
}

#[test]
fn a_node_outside_the_document_writes_nothing() {
    let mut document = parse("<a><b/></a>");
    let b = find(&document, "b");
    document.detach(b);
    let written = write(&document, C14nSubset::Tree(b), &options(Inclusive1_0, &[]));
    assert_eq!(written, "");
}

#[test]
fn a_relative_namespace_anywhere_is_an_error() {
    let document = parse("<a><b/><c xmlns:p='../x'/></a>");
    let b = C14nSubset::Tree(find(&document, "b"));
    assert_eq!(
        canonicalize(&document, b, &options(Exclusive1_0, &[])),
        Err(C14nError::RelativeNamespace("../x".into()))
    );
}

#[test]
fn deep_and_wide_documents() {
    let depth = if cfg!(miri) { 50 } else { 2000 };
    let input = format!(
        "{}{}",
        "<a xmlns:p='u:p'>".repeat(depth),
        "</a>".repeat(depth)
    );
    let options_huge = ParseOptions {
        huge: true,
        ..ParseOptions::default()
    };
    let document = parse_document(Input::utf8(input.into()), options_huge).document;
    let written = write(&document, C14nSubset::Document, &options(Inclusive1_0, &[]));
    let expected = format!(
        "<a xmlns:p=\"u:p\">{}{}",
        "<a>".repeat(depth - 1),
        "</a>".repeat(depth)
    );
    assert_eq!(written, expected);
}
