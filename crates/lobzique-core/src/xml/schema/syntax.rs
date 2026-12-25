//! Whether a schema document has the elements and attributes that XSD 1.0 allows, where
//! it allows them: the schema for schemas (part 1, appendix A) as a table. Anything
//! else, such as a feature of XSD 1.1, is an error, not something to skip.

use super::source::{attribute, local_name, Source};
use super::value::is_nc_name;
use super::SchemaError;
use crate::dom::{NodeId, NodeKind};
use crate::xml::cursor::is_space;
use std::collections::HashSet;

/// The attributes of an element, and its children: groups in order, each with
/// whether it can have several.
type Rule = (&'static str, &'static [(&'static str, bool)]);

pub(super) const FACETS: &str = "minExclusive minInclusive maxExclusive maxInclusive totalDigits \
    fractionDigits length minLength maxLength enumeration whiteSpace pattern";
const PARTICLES: &str = "group all choice sequence";
const ATTRIBUTES: (&str, bool) = ("attribute attributeGroup", true);
const ANY_ATTRIBUTE: (&str, bool) = ("anyAttribute", false);

fn rule(name: &str, parent: &str) -> Option<Rule> {
    let is_global = matches!(parent, "schema" | "redefine");
    Some(match name {
        "element" => (
            match is_global {
                true => "name type substitutionGroup default fixed nillable abstract final block",
                false => "name ref type minOccurs maxOccurs default fixed nillable block form",
            },
            &[
                ("simpleType complexType", false),
                ("unique key keyref", true),
            ],
        ),
        "attribute" => (
            match is_global {
                true => "name type default fixed",
                false => "name ref type use default fixed form",
            },
            &[("simpleType", false)],
        ),
        "complexType" => (
            match is_global {
                true => "name mixed abstract final block",
                false => "mixed",
            },
            &[
                ("simpleContent complexContent", false),
                (PARTICLES, false),
                ATTRIBUTES,
                ANY_ATTRIBUTE,
            ],
        ),
        "simpleContent" => ("", &[("restriction extension", false)]),
        "complexContent" => ("mixed", &[("restriction extension", false)]),
        "restriction" => (
            "base",
            match parent {
                "simpleType" => &[("simpleType", false), (FACETS, true)],
                "simpleContent" => &[
                    ("simpleType", false),
                    (FACETS, true),
                    ATTRIBUTES,
                    ANY_ATTRIBUTE,
                ],
                _ => &[(PARTICLES, false), ATTRIBUTES, ANY_ATTRIBUTE],
            },
        ),
        "extension" => (
            "base",
            match parent {
                "simpleContent" => &[ATTRIBUTES, ANY_ATTRIBUTE],
                _ => &[(PARTICLES, false), ATTRIBUTES, ANY_ATTRIBUTE],
            },
        ),
        "group" if is_global => ("name", &[("all choice sequence", false)]),
        "group" => ("ref minOccurs maxOccurs", &[]),
        "all" | "choice" | "sequence" => (
            match parent {
                "group" => "",
                _ => "minOccurs maxOccurs",
            },
            match name {
                "all" => &[("element", true)],
                _ => &[("element group choice sequence any", true)],
            },
        ),
        "any" => ("namespace processContents minOccurs maxOccurs", &[]),
        "anyAttribute" => ("namespace processContents", &[]),
        "attributeGroup" if is_global => ("name", &[ATTRIBUTES, ANY_ATTRIBUTE]),
        "attributeGroup" => ("ref", &[]),
        "simpleType" => (
            if is_global { "name final" } else { "" },
            &[("restriction list union", false)],
        ),
        "list" => ("itemType", &[("simpleType", false)]),
        "union" => ("memberTypes", &[("simpleType", true)]),
        "enumeration" | "pattern" => ("value", &[]),
        "unique" | "key" => ("name", &[("selector", false), ("field", true)]),
        "keyref" => ("name refer", &[("selector", false), ("field", true)]),
        "selector" | "field" => ("xpath", &[]),
        "notation" => ("name public system", &[]),
        "include" => ("schemaLocation", &[]),
        "import" => ("namespace schemaLocation", &[]),
        "redefine" => (
            "schemaLocation",
            &[("simpleType complexType group attributeGroup", true)],
        ),
        "schema" => (
            "targetNamespace version finalDefault blockDefault attributeFormDefault \
             elementFormDefault",
            &[
                ("include import redefine", true),
                (
                    "simpleType complexType group attributeGroup element attribute notation",
                    true,
                ),
            ],
        ),
        "annotation" => ("", &[("appinfo documentation", true)]),
        _ if has_word(FACETS, name) => ("value fixed", &[]),
        _ => return None,
    })
}

/// The attributes and children that an element can't be without
fn required(name: &str, parent: &str) -> (&'static str, &'static str) {
    let is_global = matches!(parent, "schema" | "redefine");
    match name {
        "element" | "attribute" if is_global => ("name", ""),
        "complexType" if is_global => ("name", ""),
        "attributeGroup" if is_global => ("name", ""),
        "group" if is_global => ("name", "all choice sequence"),
        "simpleType" if is_global => ("name", "restriction list union"),
        "simpleType" => ("", "restriction list union"),
        "simpleContent" | "complexContent" => ("", "restriction extension"),
        "restriction" if parent != "simpleType" => ("base", ""),
        "extension" => ("base", ""),
        "group" | "attributeGroup" => ("ref", ""),
        "unique" | "key" => ("name", "selector field"),
        "keyref" => ("name refer", "selector field"),
        "selector" | "field" => ("xpath", ""),
        "notation" => ("name", ""),
        _ if has_word(FACETS, name) => ("value", ""),
        _ => ("", ""),
    }
}

fn has_word(list: &str, word: &str) -> bool {
    list.split_ascii_whitespace().any(|other| other == word)
}

pub(super) fn check(source: &Source) -> Result<(), SchemaError> {
    let document = &source.document;
    let mut ids = HashSet::new();
    let mut pending = vec![(source.root, "")];
    while let Some((element, parent)) = pending.pop() {
        let name = local_name(document, element).expect("only those of XSD are added");
        let fail = |message: String| Err(error(source, element, &message));
        let (attributes, children) = rule(name, parent).expect("the parent allows only known ones");
        for &id in document.attributes(element) {
            let NodeKind::Attribute(found) = document.node_kind(id) else {
                continue;
            };
            let found_name = &*found.name.local;
            if &*found.name.ns == super::components::XSD
                || found.name.ns.is_empty()
                    && !has_word(attributes, found_name)
                    && found_name != "id"
            {
                return fail(format!("The attribute '{found_name}' is not allowed."));
            }
            if !found.name.ns.is_empty() {
                continue;
            }
            let value = attribute(document, element, found_name).unwrap_or_default();
            if !is_valid(name, found_name, &value)
                || found_name == "id" && !ids.insert(value.clone())
            {
                return fail(format!(
                    "The value '{value}' of '{found_name}' is not valid."
                ));
            }
        }
        let (required_attributes, required_children) = required(name, parent);
        for wanted in required_attributes.split_ascii_whitespace() {
            if attribute(document, element, wanted).is_none() {
                return fail(format!("The attribute '{wanted}' is required but missing."));
            }
        }

        let mut group = 0;
        let mut found_in_group = false;
        let mut found_names = Vec::new();
        for child in document.children(element) {
            match document.node_kind(child) {
                NodeKind::Element(_) => {}
                NodeKind::Text(text) | NodeKind::CData(text)
                    if !text.iter().all(|&byte| is_space(byte)) =>
                {
                    return fail("It can't have text.".to_owned());
                }
                NodeKind::EntityReference(_) => {
                    return fail("It can't have an entity that is not loaded.".to_owned());
                }
                _ => continue,
            }
            let child_name = local_name(document, child).unwrap_or_default();
            if child_name == "annotation" && name != "annotation" {
                let is_first = found_names.is_empty();
                if !is_first && !matches!(name, "schema" | "redefine") {
                    return fail("The annotation is not at its start.".to_owned());
                }
                found_names.push(child_name);
                pending.push((child, "annotated"));
                continue;
            }
            let place = children
                .iter()
                .skip(group)
                .position(|(names, _)| has_word(names, child_name))
                .map(|offset| group + offset);
            let Some(place) =
                place.filter(|&place| place > group || !found_in_group || children[place].1)
            else {
                let child_name =
                    String::from_utf8_lossy(document.node_name(child).unwrap_or_default());
                return fail(format!("The content is not valid at '{child_name}'."));
            };
            group = place;
            found_in_group = true;
            found_names.push(child_name);
            if name == "complexType" && found_names.len() > 1 {
                let first = found_names.iter().find(|name| **name != "annotation");
                if first.is_some_and(|first| first.ends_with("Content"))
                    && Some(&child_name) != first
                {
                    return fail(format!("The content is not valid at '{child_name}'."));
                }
            }
            // What annotations contain is not for schemas.
            if name != "annotation" {
                pending.push((child, name));
            }
        }
        let missing = match required_children {
            // Both are required.
            "selector field" => ["selector", "field"]
                .iter()
                .any(|n| !found_names.contains(n)),
            "" => false,
            any => !found_names.iter().any(|name| has_word(any, name)),
        };
        if missing {
            return fail(format!("It has none of: {required_children}."));
        }
    }
    Ok(())
}

fn is_valid(element: &str, attribute: &str, value: &str) -> bool {
    let is_one_of = |list| has_word(list, value);
    let is_list_of = |list| {
        value == "#all"
            || value
                .split(' ')
                .all(|word| word.is_empty() || has_word(list, word))
    };
    let is_qualified_name = |name: &str| match name.split_once(':') {
        Some((prefix, local)) => is_nc_name(prefix) && is_nc_name(local),
        None => is_nc_name(name),
    };
    match attribute {
        "id" | "name" => is_nc_name(value),
        "ref" | "type" | "base" | "itemType" | "refer" | "substitutionGroup" => {
            is_qualified_name(value)
        }
        "memberTypes" => value
            .split(' ')
            .all(|name| name.is_empty() || is_qualified_name(name)),
        "minOccurs" => is_count(value),
        "maxOccurs" => is_count(value) || value == "unbounded",
        "nillable" | "abstract" | "mixed" => is_one_of("true false 1 0"),
        "fixed" if has_word(FACETS, element) => is_one_of("true false 1 0"),
        "form" | "elementFormDefault" | "attributeFormDefault" => {
            is_one_of("qualified unqualified")
        }
        "use" => is_one_of("optional prohibited required"),
        "processContents" => is_one_of("strict lax skip"),
        "block" | "blockDefault" if element != "complexType" => {
            is_list_of("extension restriction substitution")
        }
        "block" => is_list_of("extension restriction"),
        "final" if element == "simpleType" => is_list_of("list union restriction"),
        "final" => is_list_of("extension restriction"),
        "finalDefault" => is_list_of("extension restriction list union"),
        "namespace" if element != "import" => {
            is_one_of("##any ##other")
                || value.split(' ').all(|word| {
                    !word.starts_with("##") || matches!(word, "##targetNamespace" | "##local")
                })
        }
        _ => true,
    }
}

fn is_count(value: &str) -> bool {
    let digits = value.strip_prefix('+').unwrap_or(value);
    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
}

/// An error at an element of a schema document
pub(super) fn error(source: &Source, element: NodeId, message: &str) -> SchemaError {
    let document = &source.document;
    let name = String::from_utf8_lossy(document.node_name(element).unwrap_or_default());
    // Anonymous components are told by the nearest one with a name.
    let named = std::iter::once(element)
        .chain(document.ancestors(element))
        .find_map(|node| attribute(document, node, "name"));
    let message = match named {
        Some(named) => format!("Element '{name}' (in '{named}'): {message}"),
        None => format!("Element '{name}': {message}"),
    };
    SchemaError {
        message,
        file: source.file.clone(),
        line: document.line(element),
    }
}
