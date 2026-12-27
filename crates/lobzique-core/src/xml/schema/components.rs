//! What a schema is compiled to (XSD 1.0, part 1, section 3): components in lists,
//! which refer to each other by index.

use super::content::Model;
use super::identity::Constraint;
use super::simple::SimpleType;
use super::value::Value;
use std::collections::HashMap;

pub(super) const XSD: &str = "http://www.w3.org/2001/XMLSchema";
pub(super) const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";

/// A string that the schema has. Names of documents are only looked up,
/// so they take no memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct Symbol(u32);

impl Symbol {
    /// No namespace
    pub const EMPTY: Symbol = Symbol(0);
    /// Any string that the schema doesn't have
    pub const UNKNOWN: Symbol = Symbol(u32::MAX);
}

#[derive(Debug)]
pub(super) struct Symbols {
    ids: HashMap<Box<str>, Symbol>,
    texts: Vec<Box<str>>,
}

impl Symbols {
    pub fn new() -> Symbols {
        let mut symbols = Symbols {
            ids: HashMap::new(),
            texts: Vec::new(),
        };
        symbols.add("");
        symbols
    }

    pub fn add(&mut self, text: &str) -> Symbol {
        if let Some(&id) = self.ids.get(text) {
            return id;
        }
        let id = Symbol(self.texts.len() as u32);
        self.ids.insert(text.into(), id);
        self.texts.push(text.into());
        id
    }

    pub fn find(&self, text: &str) -> Symbol {
        self.ids.get(text).copied().unwrap_or(Symbol::UNKNOWN)
    }

    pub fn text(&self, symbol: Symbol) -> &str {
        &self.texts[symbol.0 as usize]
    }

    /// `{namespace}local`, as libxml2 writes names
    pub fn describe(&self, name: Name) -> String {
        describe(self.text(name.namespace), self.text(name.local))
    }

    /// The same, but `xs:local` for a built-in type
    pub fn type_name(&self, name: Name) -> String {
        match self.text(name.namespace) {
            XSD => format!("xs:{}", self.text(name.local)),
            _ => self.describe(name),
        }
    }
}

pub(super) fn describe(namespace: &str, local: &str) -> String {
    match namespace {
        "" => local.to_owned(),
        _ => format!("{{{namespace}}}{local}"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Name {
    pub namespace: Symbol,
    pub local: Symbol,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct TypeId(pub usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct ElementId(pub usize);

#[derive(Debug)]
pub(super) struct Components {
    pub symbols: Symbols,
    pub types: Vec<Type>,
    pub elements: Vec<Element>,
    pub constraints: Vec<Constraint>,
    pub global_types: HashMap<Name, TypeId>,
    pub global_elements: HashMap<Name, ElementId>,
    pub global_attributes: HashMap<Name, Attribute>,
}

impl Components {
    /// `TypeId` 0 is `anyType`, 1 `anySimpleType`.
    pub const ANY_TYPE: TypeId = TypeId(0);
    pub const ANY_SIMPLE_TYPE: TypeId = TypeId(1);

    pub fn simple(&self, id: TypeId) -> Option<&SimpleType> {
        match &self.types[id.0] {
            Type::Simple(simple) => Some(simple),
            Type::Complex(_) => None,
        }
    }

    /// Whether `derived` is `base` or derives from it without a method in `blocked`
    /// (3.4.6 and 3.14.6, "Type Derivation OK").
    pub fn derives(&self, derived: TypeId, base: TypeId, blocked: Methods) -> bool {
        derives(derived, base, blocked, |id| {
            let (parent, method) = match &self.types[id.0] {
                Type::Simple(simple) => (simple.base, Methods::RESTRICTION),
                Type::Complex(complex) => (complex.base, complex.method),
            };
            (parent, method, self.simple(id))
        })
    }

    pub fn substitute(&self, head: ElementId, name: Name) -> Option<ElementId> {
        let element = &self.elements[head.0];
        if element.name == name {
            return Some(head);
        }
        element
            .members
            .iter()
            .copied()
            .find(|member| self.elements[member.0].name == name)
    }
}

pub(super) fn derives<'a>(
    derived: TypeId,
    base: TypeId,
    blocked: Methods,
    step: impl Fn(TypeId) -> (TypeId, Methods, Option<&'a SimpleType>),
) -> bool {
    let mut current = derived;
    loop {
        if current == base {
            return true;
        }
        let (parent, method, _) = step(current);
        if current == Components::ANY_TYPE || blocked.contains(method) {
            break;
        }
        current = parent;
    }
    let members = if base == Components::ANY_TYPE {
        &[][..]
    } else {
        step(base).2.map_or(&[][..], SimpleType::own_members)
    };
    // Unions can only have members that were compiled before them, so this ends.
    members
        .iter()
        .any(|&member| derives(derived, member, blocked, &step as &dyn Fn(_) -> _))
}

/// Methods of derivation, and substitution
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Methods(u8);

impl Methods {
    pub const NONE: Methods = Methods(0);
    pub const RESTRICTION: Methods = Methods(1);
    pub const EXTENSION: Methods = Methods(2);
    pub const SUBSTITUTION: Methods = Methods(4);
    pub const LIST: Methods = Methods(8);
    pub const UNION: Methods = Methods(16);
    pub const ALL: Methods = Methods(31);

    pub fn contains(self, other: Methods) -> bool {
        self.0 & other.0 != 0
    }

    pub fn and(self, other: Methods) -> Methods {
        Methods(self.0 | other.0)
    }
}

#[derive(Debug)]
pub(super) enum Type {
    Simple(Box<SimpleType>),
    Complex(ComplexType),
}

#[derive(Debug)]
pub(super) struct ComplexType {
    pub base: TypeId,
    pub method: Methods,
    pub is_abstract: bool,
    pub block: Methods,
    pub last: Methods,
    pub attributes: Attributes,
    pub content: Content,
}

#[derive(Debug)]
pub(super) enum Content {
    Empty,
    Simple(TypeId),
    Elements { is_mixed: bool, model: Model },
}

#[derive(Clone, Debug, Default)]
pub(super) struct Attributes {
    pub uses: Vec<AttributeUse>,
    pub wildcard: Option<Wildcard>,
}

#[derive(Clone, Debug)]
pub(super) struct AttributeUse {
    pub name: Name,
    pub is_required: bool,
    pub attribute: Attribute,
}

#[derive(Clone, Debug)]
pub(super) struct Attribute {
    pub of_type: TypeId,
    pub constraint: Option<ValueConstraint>,
}

/// A default or fixed value
#[derive(Clone, Debug)]
pub(super) struct ValueConstraint {
    pub is_fixed: bool,
    pub text: String,
    /// None for the mixed content of an element, which is only text
    pub value: Option<Value>,
}

#[derive(Debug)]
pub(super) struct Element {
    pub name: Name,
    pub of_type: TypeId,
    pub is_abstract: bool,
    pub is_nillable: bool,
    pub block: Methods,
    pub last: Methods,
    pub constraint: Option<ValueConstraint>,
    pub head: Option<ElementId>,
    /// The other elements that can be in its place, those of its substitution group
    pub members: Vec<ElementId>,
    /// Indices into `Components::constraints`
    pub identity: Vec<usize>,
}

/// From the strongest to the weakest
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Process {
    Strict,
    Lax,
    Skip,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Namespaces {
    Any,
    /// Neither this one nor none
    Not(Symbol),
    Only(Vec<Symbol>),
}

#[derive(Clone, Debug)]
pub(super) struct Wildcard {
    pub namespaces: Namespaces,
    pub process: Process,
}

impl Namespaces {
    pub fn allow(&self, namespace: Symbol) -> bool {
        match self {
            Namespaces::Any => true,
            Namespaces::Not(other) => namespace != *other && namespace != Symbol::EMPTY,
            Namespaces::Only(list) => list.contains(&namespace),
        }
    }

    /// 3.10.6, "Wildcard Subset"
    pub fn is_subset(&self, other: &Namespaces) -> bool {
        match (self, other) {
            (_, Namespaces::Any) => true,
            (Namespaces::Only(list), _) => list.iter().all(|&namespace| other.allow(namespace)),
            (Namespaces::Not(a), Namespaces::Not(b)) => a == b || *b == Symbol::EMPTY,
            _ => false,
        }
    }

    pub fn overlaps(&self, other: &Namespaces) -> bool {
        match (self, other) {
            (Namespaces::Only(list), other) | (other, Namespaces::Only(list)) => {
                list.iter().any(|&namespace| other.allow(namespace))
            }
            _ => true,
        }
    }

    /// 3.10.6, "Attribute Wildcard Union". None if it can't be expressed.
    pub fn union(&self, other: &Namespaces) -> Option<Namespaces> {
        Some(match (self, other) {
            (Namespaces::Any, _) | (_, Namespaces::Any) => Namespaces::Any,
            (Namespaces::Only(a), Namespaces::Only(b)) => {
                let mut list = a.clone();
                list.extend(b.iter().filter(|namespace| !a.contains(namespace)));
                Namespaces::Only(list)
            }
            (Namespaces::Not(a), Namespaces::Not(b)) if a == b => Namespaces::Not(*a),
            (Namespaces::Not(_), Namespaces::Not(_)) => Namespaces::Not(Symbol::EMPTY),
            (Namespaces::Not(not), Namespaces::Only(list))
            | (Namespaces::Only(list), Namespaces::Not(not)) => {
                match (list.contains(not), list.contains(&Symbol::EMPTY)) {
                    (true, true) => Namespaces::Any,
                    (true, false) => Namespaces::Not(Symbol::EMPTY),
                    (false, true) => return None,
                    (false, false) => Namespaces::Not(*not),
                }
            }
        })
    }

    /// 3.10.6, "Attribute Wildcard Intersection". None if it can't be expressed.
    pub fn intersection(&self, other: &Namespaces) -> Option<Namespaces> {
        Some(match (self, other) {
            (Namespaces::Any, other) | (other, Namespaces::Any) => other.clone(),
            (Namespaces::Only(list), other) | (other, Namespaces::Only(list)) => {
                let allowed = list.iter().filter(|&&namespace| other.allow(namespace));
                Namespaces::Only(allowed.copied().collect())
            }
            (Namespaces::Not(a), Namespaces::Not(b)) if a == b || *b == Symbol::EMPTY => {
                Namespaces::Not(*a)
            }
            (Namespaces::Not(Symbol::EMPTY), Namespaces::Not(b)) => Namespaces::Not(*b),
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Namespaces, Symbol};
    use Namespaces::{Any, Not, Only};

    const A: Symbol = Symbol(1);
    const B: Symbol = Symbol(2);
    const NONE: Symbol = Symbol::EMPTY;

    #[test]
    fn operations_on_wildcards_agree_with_membership() {
        let all = [
            Any,
            Not(A),
            Not(B),
            Not(NONE),
            Only(vec![]),
            Only(vec![A]),
            Only(vec![NONE]),
            Only(vec![A, NONE]),
            Only(vec![A, B]),
        ];
        let namespaces = [A, B, NONE, Symbol::UNKNOWN];
        for a in &all {
            for b in &all {
                let both = |namespace| (a.allow(namespace), b.allow(namespace));
                let holds = |check: fn((bool, bool)) -> bool| namespaces.map(both).map(check);
                if let Some(union) = a.union(b) {
                    assert_eq!(namespaces.map(|n| union.allow(n)), holds(|(a, b)| a || b));
                }
                if let Some(intersection) = a.intersection(b) {
                    let allowed = namespaces.map(|n| intersection.allow(n));
                    assert_eq!(allowed, holds(|(a, b)| a && b), "{a:?} {b:?}");
                }
                assert_eq!(
                    a.is_subset(b),
                    holds(|(a, b)| !a || b) == [true; 4],
                    "{a:?} {b:?}"
                );
                assert_eq!(
                    a.overlaps(b),
                    holds(|(a, b)| a && b) != [false; 4],
                    "{a:?} {b:?}"
                );
            }
        }
    }
}
