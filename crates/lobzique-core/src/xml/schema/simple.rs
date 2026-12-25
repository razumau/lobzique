//! Simple types and their facets (XSD 1.0, part 2, section 4).

use super::components::{Components, Methods, Name, TypeId};
use super::pattern::Pattern;
use super::value::{self, Primitive, Value};
use super::{code, Fault};
use std::borrow::Cow;
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum WhiteSpace {
    Preserve,
    Replace,
    Collapse,
}

/// What the built-in types derived from `string` and `decimal` allow. The spec has
/// patterns for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lexical {
    Any,
    Integer,
    Language,
    NameToken,
    Name,
    NcName,
}

/// Types whose values refer to each other or to the document
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reference {
    Id,
    IdRef,
    Entity,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Variety {
    /// `anySimpleType`
    Any,
    Atomic(Primitive),
    List(TypeId),
    Union(Vec<TypeId>),
}

#[derive(Clone, Debug)]
pub(super) struct SimpleType {
    /// None for an anonymous type
    pub name: Option<Name>,
    pub base: TypeId,
    pub variety: Variety,
    pub lexical: Lexical,
    pub reference: Option<Reference>,
    pub last: Methods,
    pub facets: Facets,
}

/// The facets of a type with those it inherits
#[derive(Clone, Debug)]
pub(super) struct Facets {
    pub white_space: WhiteSpace,
    pub length: Option<usize>,
    pub min_length: Option<usize>,
    pub max_length: Option<usize>,
    pub total_digits: Option<usize>,
    pub fraction_digits: Option<usize>,
    pub min: Option<Bound>,
    pub max: Option<Bound>,
    pub enumeration: Option<Vec<(String, Value)>>,
    /// One pattern of each step of derivation has to match.
    pub patterns: Vec<Vec<Pattern>>,
    pub fixed: Vec<&'static str>,
}

#[derive(Clone, Debug)]
pub(super) struct Bound {
    pub text: String,
    pub value: Value,
    pub is_inclusive: bool,
    /// The range of a built-in type. libxml2 reports a value outside it as malformed.
    pub is_built_in: bool,
}

impl Bound {
    /// Whether a lower bound allows `value`. An upper one wants the reverse order.
    fn allows(&self, value: &Value, wanted: Ordering) -> bool {
        match value.compare(&self.value) {
            Some(Ordering::Equal) => self.is_inclusive,
            order => order == Some(wanted),
        }
    }
}

impl Facets {
    pub fn new(white_space: WhiteSpace) -> Facets {
        Facets {
            white_space,
            length: None,
            min_length: None,
            max_length: None,
            total_digits: None,
            fraction_digits: None,
            min: None,
            max: None,
            enumeration: None,
            patterns: Vec::new(),
            fixed: Vec::new(),
        }
    }
}

impl SimpleType {
    /// The members of a union without facets, whose derived types derive from the union
    /// too (3.14.6).
    pub fn own_members(&self) -> &[TypeId] {
        match &self.variety {
            Variety::Union(members)
                if self.facets.enumeration.is_none() && self.facets.patterns.is_empty() =>
            {
                members
            }
            _ => &[],
        }
    }
}

pub(super) fn normalize(text: &str, white_space: WhiteSpace) -> Cow<'_, str> {
    const SPACES: [char; 4] = [' ', '\t', '\n', '\r'];
    match white_space {
        WhiteSpace::Replace if text.contains(&SPACES[1..]) => {
            Cow::Owned(text.replace(&SPACES[1..], " "))
        }
        WhiteSpace::Collapse if text.contains(SPACES) => {
            let words = text.split(SPACES).filter(|word| !word.is_empty());
            Cow::Owned(words.collect::<Vec<_>>().join(" "))
        }
        _ => Cow::Borrowed(text),
    }
}

/// A valid value
#[derive(Debug)]
pub(super) struct Valid {
    pub value: Value,
    /// With its white space normalized
    pub text: String,
    pub references: Vec<(Reference, String)>,
}

/// Checks `text` against the simple type `id` ("String Valid", 3.14.4).
pub(super) fn check(
    components: &impl Types,
    id: TypeId,
    text: &str,
    namespaces: value::Namespaces,
) -> Result<Valid, Fault> {
    let simple = components.simple_type(id);
    crate::work::add(text.len());
    let text = normalize(text, simple.facets.white_space);
    let not_valid = |what: &str, code: i32| {
        let name = match simple.name {
            Some(name) => format!("{what} '{}'", components.type_name(name)),
            None => format!("local {what}"),
        };
        Fault::new(
            code,
            format!(
                "'{}' is not a valid value of the {name}.",
                super::shown(&text)
            ),
        )
    };
    let valid = match &simple.variety {
        Variety::Any => Valid {
            value: Value::String(text.clone().into_owned()),
            text: text.into_owned(),
            references: Vec::new(),
        },
        Variety::Atomic(primitive) => {
            let value = simple
                .lexical
                .allows(&text)
                .then(|| Value::parse(*primitive, &text, namespaces))
                .flatten()
                .filter(|value| simple.facets.is_in_built_in_range(value))
                .ok_or_else(|| not_valid("atomic type", code::DATATYPE))?;
            let references = simple
                .reference
                .map(|reference| (reference, text.clone().into_owned()));
            Valid {
                value,
                text: text.into_owned(),
                references: references.into_iter().collect(),
            }
        }
        Variety::List(item) => {
            let mut values = Vec::new();
            let mut references = Vec::new();
            for word in text.split(' ').filter(|word| !word.is_empty()) {
                let valid = check(components, *item, word, namespaces)
                    .map_err(|_| not_valid("list type", code::DATATYPE))?;
                values.push(valid.value);
                references.extend(valid.references);
            }
            Valid {
                value: Value::List(values),
                text: text.into_owned(),
                references,
            }
        }
        // Its white space is that of the member.
        Variety::Union(members) => members
            .iter()
            .find_map(|&member| check(components, member, &text, namespaces).ok())
            .ok_or_else(|| not_valid("union type", code::DATATYPE_UNION))?,
    };
    simple.facets.check(&valid.text, &valid.value)?;
    Ok(valid)
}

/// The simple types, while they are compiled and after.
pub(super) trait Types {
    fn simple_type(&self, id: TypeId) -> &SimpleType;
    /// As libxml2 writes the names of types
    fn type_name(&self, name: Name) -> String;
}

impl Types for Components {
    fn simple_type(&self, id: TypeId) -> &SimpleType {
        self.simple(id).expect("the compiler checked that it is")
    }

    fn type_name(&self, name: Name) -> String {
        self.symbols.type_name(name)
    }
}

impl Lexical {
    fn allows(self, text: &str) -> bool {
        match self {
            Lexical::Any => true,
            Lexical::Integer => !text.contains('.'),
            Lexical::Language => text.split('-').enumerate().all(|(index, part)| {
                let is_valid = |byte: u8| match index {
                    0 => byte.is_ascii_alphabetic(),
                    _ => byte.is_ascii_alphanumeric(),
                };
                (1..=8).contains(&part.len()) && part.bytes().all(is_valid)
            }),
            Lexical::NameToken => {
                !text.is_empty() && text.chars().all(crate::xml::cursor::is_name_char)
            }
            Lexical::Name => value::is_name(text),
            Lexical::NcName => value::is_nc_name(text),
        }
    }
}

impl Facets {
    fn is_in_built_in_range(&self, value: &Value) -> bool {
        let ends = [(&self.min, Ordering::Greater), (&self.max, Ordering::Less)];
        ends.into_iter().all(|(bound, wanted)| {
            let built_in = bound.as_ref().filter(|bound| bound.is_built_in);
            built_in.is_none_or(|bound| bound.allows(value, wanted))
        })
    }

    fn check(&self, text: &str, value: &Value) -> Result<(), Fault> {
        let shown = super::shown(text);
        let fault = |code, facet: &str, message: String| {
            Err(Fault::new(code, format!("[facet '{facet}'] {message}")))
        };
        if let Some(length) = value.length() {
            let wrong = |code, facet, problem: &str, limit: usize| {
                let message =
                    format!("The value has a length of '{length}'; this {problem} of '{limit}'.");
                fault(code, facet, message)
            };
            if let Some(limit) = self.length.filter(|&limit| length != limit) {
                return wrong(
                    code::LENGTH,
                    "length",
                    "differs from the allowed length",
                    limit,
                );
            }
            if let Some(limit) = self.min_length.filter(|&limit| length < limit) {
                let problem = "underruns the allowed minimum length";
                return wrong(code::MIN_LENGTH, "minLength", problem, limit);
            }
            if let Some(limit) = self.max_length.filter(|&limit| length > limit) {
                let problem = "exceeds the allowed maximum length";
                return wrong(code::MAX_LENGTH, "maxLength", problem, limit);
            }
        }
        if let Some(allowed) = &self.enumeration {
            if allowed.iter().all(|(_, other)| other != value) {
                let texts: Vec<_> = allowed
                    .iter()
                    .map(|(text, _)| format!("'{text}'"))
                    .collect();
                let texts = texts.join(", ");
                let set = super::shown(&texts);
                let message =
                    format!("The value '{shown}' is not an element of the set {{{set}}}.");
                return fault(code::ENUMERATION, "enumeration", message);
            }
        }
        for patterns in &self.patterns {
            if !patterns.iter().any(|pattern| pattern.is_match(text)) {
                let source = super::shown(&patterns[0].source);
                let message =
                    format!("The value '{shown}' is not accepted by the pattern '{source}'.");
                return fault(code::PATTERN, "pattern", message);
            }
        }
        if let Some(bound) = &self.min {
            if !bound.allows(value, Ordering::Greater) {
                return match bound.is_inclusive {
                    true => fault(
                        code::MIN_INCLUSIVE,
                        "minInclusive",
                        format!(
                            "The value '{shown}' is less than the minimum value allowed ('{}').",
                            bound.text
                        ),
                    ),
                    false => fault(
                        code::MIN_EXCLUSIVE,
                        "minExclusive",
                        format!("The value '{shown}' must be greater than '{}'.", bound.text),
                    ),
                };
            }
        }
        if let Some(bound) = &self.max {
            if !bound.allows(value, Ordering::Less) {
                return match bound.is_inclusive {
                    true => fault(
                        code::MAX_INCLUSIVE,
                        "maxInclusive",
                        format!(
                            "The value '{shown}' is greater than the maximum value allowed ('{}').",
                            bound.text
                        ),
                    ),
                    false => fault(
                        code::MAX_EXCLUSIVE,
                        "maxExclusive",
                        format!("The value '{shown}' must be less than '{}'.", bound.text),
                    ),
                };
            }
        }
        if let Value::Decimal(decimal) = value {
            let fraction = decimal.fraction.len();
            if let Some(limit) = self.total_digits {
                if decimal.integer.len() + fraction > limit {
                    let message = format!(
                        "The value '{shown}' has more digits than are allowed ('{limit}')."
                    );
                    return fault(code::TOTAL_DIGITS, "totalDigits", message);
                }
            }
            if let Some(limit) = self.fraction_digits.filter(|&limit| fraction > limit) {
                let message = format!(
                    "The value '{shown}' has more fractional digits than are allowed ('{limit}')."
                );
                return fault(code::FRACTION_DIGITS, "fractionDigits", message);
            }
        }
        Ok(())
    }
}
