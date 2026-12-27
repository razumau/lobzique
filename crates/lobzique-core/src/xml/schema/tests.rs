use super::{code, Schema, SchemaError, Violation, MAX_VIOLATIONS};
use crate::dom::{Document, NodeId};
use crate::xml::{parse_document, Input, ParseOptions};

fn document(xml: &str) -> Document {
    let parsed = parse_document(Input::utf8(xml.into()), ParseOptions::default());
    assert!(parsed.is_well_formed(), "{:?}", parsed.errors);
    parsed.document
}

fn schema_of(content: &str) -> Result<Schema, SchemaError> {
    let xsd = format!(
        "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' xmlns='urn:a' \
         targetNamespace='urn:a' elementFormDefault='qualified'>{content}</xs:schema>"
    );
    Schema::new(&document(&xsd), None)
}

fn violations(content: &str, xml: &str) -> Vec<Violation> {
    let schema = schema_of(content).expect("the schema is valid");
    schema.validate(&document(xml))
}

fn codes(content: &str, xml: &str) -> Vec<i32> {
    violations(content, xml)
        .iter()
        .map(|violation| violation.code)
        .collect()
}

const PAIR: &str = "<xs:element name='r'><xs:complexType><xs:sequence>\
    <xs:element name='a' type='xs:int'/><xs:element name='b' minOccurs='0'/>\
    </xs:sequence></xs:complexType></xs:element>";

const XSI: &str = "xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance'";

#[test]
fn a_valid_document_has_no_violations() {
    let valid = "<!--c--><r xmlns='urn:a'> <a>1<!--c-->2</a><?pi?><b><![CDATA[x]]></b></r>";
    assert_eq!(violations(PAIR, valid), []);
}

#[test]
fn a_violation_names_its_element() {
    let xml = document("<r xmlns='urn:a'><a>x</a></r>");
    let found = schema_of(PAIR).unwrap().validate(&xml);
    assert_eq!(found.len(), 1);
    let root = xml.first_child(NodeId::DOCUMENT).unwrap();
    assert_eq!(found[0].node, xml.first_child(root));
    assert!(found[0].message.starts_with("Element '{urn:a}a': "));
}

#[test]
fn only_the_first_violation_of_a_content_model_counts() {
    for content in ["<b/>", "<b/><b/>", "<c/><a>1</a>", ""] {
        assert_eq!(
            codes(PAIR, &format!("<r xmlns='urn:a'>{content}</r>")),
            [code::CONTENT],
            "{content}"
        );
    }
}

#[test]
fn a_document_without_a_root_is_not_valid() {
    let schema = schema_of(PAIR).unwrap();
    let empty = Document::new(crate::dom::DocumentKind::Xml);
    assert_eq!(schema.validate(&empty).len(), 1);
    assert!(Schema::new(&empty, None).is_err());
}

#[test]
fn an_undeclared_root_is_not_valid_even_with_a_type() {
    let schema = format!("{PAIR}<xs:complexType name='t'/>");
    let typed = format!("<q xmlns:a='urn:a' {XSI} xsi:type='a:t'/>");
    let built_in =
        format!("<q {XSI} xmlns:xs='http://www.w3.org/2001/XMLSchema' xsi:type='xs:int'>1</q>");
    for root in ["<q/>", "<r/>", "<r xmlns='urn:b'/>", &typed, &built_in] {
        assert_eq!(codes(&schema, root), [code::UNDECLARED], "{root}");
    }
}

#[test]
fn the_type_of_an_element_is_looked_up_in_the_namespaces_in_scope() {
    let schema = "<xs:complexType name='base' abstract='true'/>\
        <xs:complexType name='t'><xs:complexContent><xs:extension base='base'>\
        <xs:attribute name='n' type='xs:int' use='required'/>\
        </xs:extension></xs:complexContent></xs:complexType>\
        <xs:element name='r'><xs:complexType><xs:sequence>\
        <xs:element name='e' type='base' maxOccurs='2'/></xs:sequence></xs:complexType></xs:element>";
    let r = |content: &str| {
        let xml = format!("<r xmlns='urn:a' xmlns:p='urn:a' {XSI}>{content}</r>");
        violations(schema, &xml).len()
    };
    assert_eq!(r("<e xsi:type='t' n='1'/>"), 0);
    assert_eq!(r("<e xsi:type='p:t' n='1'/>"), 0);
    // The definition of the first element is not in scope in the second.
    assert_ne!(
        r("<e xmlns:q='urn:a' xsi:type='q:t' n='1'/><e xsi:type='q:t' n='1'/>"),
        0
    );
    assert_ne!(r("<e xmlns:p='urn:b' xsi:type='p:t' n='1'/>"), 0);
    assert_ne!(r("<e xsi:type='t'/>"), 0);
    assert_ne!(r("<e n='1'/>"), 0);
}

#[test]
fn lax_wildcards_validate_what_they_know() {
    let schema = "<xs:element name='r'><xs:complexType><xs:sequence>\
        <xs:any namespace='##any' processContents='lax'/></xs:sequence></xs:complexType>\
        </xs:element><xs:element name='n' type='xs:int'/>";
    let r = |content: &str| codes(schema, &format!("<r xmlns='urn:a'>{content}</r>"));
    assert!(r("<x xmlns='urn:x'/>").is_empty());
    assert!(r("<x xmlns='urn:x'><n xmlns='urn:a'>1</n></x>").is_empty());
    assert!(!r("<n>x</n>").is_empty());
    assert!(!r("<x xmlns='urn:x'><n xmlns='urn:a'>x</n></x>").is_empty());
}

#[test]
fn a_schema_with_a_reference_to_nothing_is_an_error() {
    for content in [
        "<xs:element name='r' type='nope'/>",
        "<xs:element name='r' type='xs:nope'/>",
        // Only XSD 1.1 has it.
        "<xs:element name='r' type='xs:dateTimeStamp'/>",
        "<xs:element name='r' substitutionGroup='nope'/>",
        "<xs:simpleType name='l'><xs:list itemType='xs:nope'/></xs:simpleType>",
        "<xs:element name='r'><xs:complexType><xs:sequence><xs:element ref='nope'/></xs:sequence>\
         </xs:complexType></xs:element>",
    ] {
        assert!(schema_of(content).is_err(), "{content}");
    }
}

#[test]
fn a_schema_with_an_unsupported_feature_is_an_error() {
    for content in [
        "<xs:complexType name='t'><xs:sequence/><xs:assert test='false()'/></xs:complexType>",
        "<xs:element name='r'><xs:alternative type='xs:int'/></xs:element>",
        "<xs:complexType name='t'><xs:nope/></xs:complexType>",
    ] {
        assert!(schema_of(content).is_err(), "{content}");
    }
}

#[test]
fn nothing_is_loaded_from_the_network() {
    for scheme in ["http", "HTTPS", "ftp"] {
        let location = format!("schemaLocation='{scheme}://127.0.0.1:1/b.xsd'");
        let schema = schema_of(&format!("<xs:import namespace='urn:b' {location}/>")).unwrap();
        assert_eq!(schema.warnings().len(), 1, "{scheme}");
        assert!(schema_of(&format!("<xs:include {location}/>")).is_err());
    }
}

#[test]
fn violations_and_their_messages_are_limited() {
    let long = "u".repeat(5000);
    let many = format!("<r xmlns='{long}'>{}</r>", "<x/>".repeat(3));
    let schema = "<xs:element name='r'><xs:complexType><xs:sequence>\
        <xs:element name='a' type='xs:int' maxOccurs='unbounded'/></xs:sequence></xs:complexType>\
        </xs:element>";
    assert!(violations(schema, &many)[0].message.len() < 500);
    let many = format!(
        "<r xmlns='urn:a'>{}</r>",
        "<a>x</a>".repeat(3 * MAX_VIOLATIONS)
    );
    assert_eq!(violations(schema, &many).len(), MAX_VIOLATIONS);
}

#[test]
fn a_bound_is_a_value_of_the_base_type() {
    let derived = |base: &str, facet: &str| {
        schema_of(&format!(
            "<xs:simpleType name='b'><xs:restriction base='xs:integer'>{base}</xs:restriction>\
             </xs:simpleType><xs:simpleType name='d'><xs:restriction base='b'>{facet}\
             </xs:restriction></xs:simpleType>"
        ))
    };
    let enumeration = "<xs:enumeration value='1'/><xs:enumeration value='5'/>";
    assert!(derived(enumeration, "<xs:minInclusive value='5'/>").is_ok());
    assert!(derived(enumeration, "<xs:minExclusive value='2'/>").is_err());
    assert!(derived("<xs:pattern value='..'/>", "<xs:maxInclusive value='100'/>").is_err());
    let exclusive = "<xs:maxExclusive value='9'/>";
    assert!(derived(exclusive, exclusive).is_err());
}

#[test]
fn a_reference_finds_keys_below_unless_different_elements_have_them() {
    let schema = "<xs:element name='r'><xs:complexType><xs:sequence>\
         <xs:element ref='g' maxOccurs='9'/><xs:element ref='i' maxOccurs='9'/>\
         </xs:sequence></xs:complexType>\
         <xs:keyref name='f' refer='k'><xs:selector xpath='a:i'/><xs:field xpath='@r'/></xs:keyref>\
         </xs:element>\
         <xs:element name='g'><xs:complexType><xs:sequence><xs:element ref='i' maxOccurs='9'/>\
         </xs:sequence></xs:complexType>\
         <xs:key name='k'><xs:selector xpath='a:i'/><xs:field xpath='@k'/></xs:key></xs:element>\
         <xs:element name='i'><xs:complexType><xs:attribute name='k' type='xs:int'/>\
         <xs:attribute name='r' type='xs:int'/></xs:complexType></xs:element>";
    let schema = schema.replace("<xs:keyref", "<xs:keyref xmlns:a='urn:a'");
    let schema = schema.replace("<xs:key ", "<xs:key xmlns:a='urn:a' ");
    let found = |content: &str| codes(&schema, &format!("<r xmlns='urn:a'>{content}</r>"));
    let groups = "<g><i k='1'/><i k='2'/></g><g><i k='2'/><i k='3'/></g>";
    assert_eq!(found(&format!("{groups}<i r='1'/><i r='03'/>")), []);
    assert_eq!(found(&format!("{groups}<i r='2'/>")), [code::IDENTITY]);
    assert_eq!(found(&format!("{groups}<i r='4'/>")), [code::IDENTITY]);
}
