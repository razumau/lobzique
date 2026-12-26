//! Schema documents to components (XSD 1.0, part 1, section 3).

use super::components::{
    derives, Attribute, AttributeUse, Attributes, ComplexType, Components, Content, Element,
    ElementId, Methods, Name, Namespaces, Process, Symbol, Symbols, Type, TypeId, ValueConstraint,
    Wildcard, XSD, XSI,
};
use super::content::{anything, Leaf, Model, Particle, Term};
use super::identity::{self, Constraint, Kind};
use super::pattern::Pattern;
use super::simple::{
    self, normalize, Bound, Facets, Lexical, Reference, SimpleType, Types, Variety, WhiteSpace,
};
use super::source::{attribute, local_name, raw_attribute, Source, Sources};
use super::syntax::{self, FACETS};
use super::value::{Primitive, Value};
use super::SchemaError;
use crate::dom::{NamespaceIndex, NodeId};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

type Result<T> = std::result::Result<T, SchemaError>;

/// How deep types can derive from each other and groups contain each other.
/// Each level is a level of recursion.
const MAX_DEPTH: usize = 200;
/// Each reference to a group is a copy, so nested ones multiply.
const MAX_PARTICLES: usize = 1_000_000;

/// An element of a schema document
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Place {
    source: usize,
    node: NodeId,
}

/// Each kind of component has its own names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Space {
    Type,
    Element,
    Attribute,
    Group,
    AttributeGroup,
    Notation,
}

impl Space {
    fn of(element: &str) -> Option<Space> {
        Some(match element {
            "simpleType" | "complexType" => Space::Type,
            "element" => Space::Element,
            "attribute" => Space::Attribute,
            "group" => Space::Group,
            "attributeGroup" => Space::AttributeGroup,
            "notation" => Space::Notation,
            _ => return None,
        })
    }

    fn describe(self) -> &'static str {
        match self {
            Space::Type => "type definition",
            Space::Element => "element declaration",
            Space::Attribute => "attribute declaration",
            Space::Group => "model group definition",
            Space::AttributeGroup => "attribute group definition",
            Space::Notation => "notation declaration",
        }
    }
}

struct Compiler<'a> {
    sources: &'a [Source],
    /// Of each source
    namespaces: Vec<NamespaceIndex<'a>>,
    symbols: Symbols,
    globals: HashMap<(Space, Name), Place>,
    /// What a definition in a `redefine` replaced
    originals: HashMap<Place, Place>,

    types: Vec<Option<Type>>,
    /// None for the built-in types
    type_places: Vec<Option<Place>>,
    type_ids: HashMap<Place, TypeId>,
    built_in: HashMap<Name, TypeId>,
    particles: HashMap<TypeId, Particle>,

    elements: Vec<Element>,
    element_ids: HashMap<Place, ElementId>,
    attributes: HashMap<Place, Attribute>,
    attribute_groups: HashMap<Place, Attributes>,
    constraints: Vec<Constraint>,
    constraint_names: HashMap<Name, usize>,
    references: Vec<(usize, Place, Name)>,
    values: Vec<(ElementId, Place, bool, String)>,

    /// The components being compiled, to find those that contain themselves
    active: HashSet<Place>,
    particle_count: usize,
}

pub(super) fn compile(sources: &Sources) -> Result<Components> {
    for source in &sources.list {
        syntax::check(source)?;
    }
    let mut compiler = Compiler {
        sources: &sources.list,
        namespaces: sources
            .list
            .iter()
            .map(|source| NamespaceIndex::new(&source.document))
            .collect(),
        symbols: Symbols::new(),
        globals: HashMap::new(),
        originals: HashMap::new(),
        types: Vec::new(),
        type_places: Vec::new(),
        type_ids: HashMap::new(),
        built_in: HashMap::new(),
        particles: HashMap::new(),
        elements: Vec::new(),
        element_ids: HashMap::new(),
        attributes: HashMap::new(),
        attribute_groups: HashMap::new(),
        constraints: Vec::new(),
        constraint_names: HashMap::new(),
        references: Vec::new(),
        values: Vec::new(),
        active: HashSet::new(),
        particle_count: 0,
    };
    compiler.add_built_in_types();
    compiler.add_globals(&sources.redefined)?;
    compiler.run()
}

impl Types for Compiler<'_> {
    fn simple_type(&self, id: TypeId) -> &SimpleType {
        match &self.types[id.0] {
            Some(Type::Simple(simple)) => simple,
            _ => unreachable!("simple types are compiled before their use"),
        }
    }

    fn type_name(&self, name: Name) -> String {
        self.symbols.type_name(name)
    }
}

/// The built-in types after the first two: name, base, what else they allow.
/// The base of a primitive type is `anySimpleType`.
const PRIMITIVES: [(&str, Primitive); 19] = [
    ("string", Primitive::String),
    ("boolean", Primitive::Boolean),
    ("decimal", Primitive::Decimal),
    ("float", Primitive::Float),
    ("double", Primitive::Double),
    ("duration", Primitive::Duration),
    ("dateTime", Primitive::DateTime),
    ("time", Primitive::Time),
    ("date", Primitive::Date),
    ("gYearMonth", Primitive::YearMonth),
    ("gYear", Primitive::Year),
    ("gMonthDay", Primitive::MonthDay),
    ("gDay", Primitive::Day),
    ("gMonth", Primitive::Month),
    ("hexBinary", Primitive::HexBinary),
    ("base64Binary", Primitive::Base64Binary),
    ("anyURI", Primitive::AnyUri),
    ("QName", Primitive::QName),
    ("NOTATION", Primitive::Notation),
];
const STRINGS: [(&str, &str, WhiteSpace, Lexical, Option<Reference>); 9] = [
    (
        "normalizedString",
        "string",
        WhiteSpace::Replace,
        Lexical::Any,
        None,
    ),
    (
        "token",
        "normalizedString",
        WhiteSpace::Collapse,
        Lexical::Any,
        None,
    ),
    (
        "language",
        "token",
        WhiteSpace::Collapse,
        Lexical::Language,
        None,
    ),
    (
        "NMTOKEN",
        "token",
        WhiteSpace::Collapse,
        Lexical::NameToken,
        None,
    ),
    ("Name", "token", WhiteSpace::Collapse, Lexical::Name, None),
    (
        "NCName",
        "Name",
        WhiteSpace::Collapse,
        Lexical::NcName,
        None,
    ),
    (
        "ID",
        "NCName",
        WhiteSpace::Collapse,
        Lexical::NcName,
        Some(Reference::Id),
    ),
    (
        "IDREF",
        "NCName",
        WhiteSpace::Collapse,
        Lexical::NcName,
        Some(Reference::IdRef),
    ),
    (
        "ENTITY",
        "NCName",
        WhiteSpace::Collapse,
        Lexical::NcName,
        Some(Reference::Entity),
    ),
];
const LISTS: [(&str, &str); 3] = [
    ("NMTOKENS", "NMTOKEN"),
    ("IDREFS", "IDREF"),
    ("ENTITIES", "ENTITY"),
];
const INTEGERS: [(&str, &str, &str, &str); 13] = [
    ("integer", "decimal", "", ""),
    ("nonPositiveInteger", "integer", "", "0"),
    ("negativeInteger", "nonPositiveInteger", "", "-1"),
    (
        "long",
        "integer",
        "-9223372036854775808",
        "9223372036854775807",
    ),
    ("int", "long", "-2147483648", "2147483647"),
    ("short", "int", "-32768", "32767"),
    ("byte", "short", "-128", "127"),
    ("nonNegativeInteger", "integer", "0", ""),
    (
        "unsignedLong",
        "nonNegativeInteger",
        "0",
        "18446744073709551615",
    ),
    ("unsignedInt", "unsignedLong", "0", "4294967295"),
    ("unsignedShort", "unsignedInt", "0", "65535"),
    ("unsignedByte", "unsignedShort", "0", "255"),
    ("positiveInteger", "nonNegativeInteger", "1", ""),
];

impl<'a> Compiler<'a> {
    fn add_built_in_types(&mut self) {
        let any_type = ComplexType {
            base: Components::ANY_TYPE,
            method: Methods::RESTRICTION,
            is_abstract: false,
            block: Methods::NONE,
            last: Methods::NONE,
            attributes: Attributes {
                uses: Vec::new(),
                wildcard: Some(Wildcard {
                    namespaces: Namespaces::Any,
                    process: Process::Lax,
                }),
            },
            content: Content::Elements {
                is_mixed: true,
                model: Model::new(Some(&anything())),
            },
        };
        self.particles.insert(Components::ANY_TYPE, anything());
        self.add_built_in("anyType", |_| Type::Complex(any_type));
        let any_simple = SimpleType {
            name: None,
            base: Components::ANY_TYPE,
            variety: Variety::Any,
            lexical: Lexical::Any,
            reference: None,
            last: Methods::NONE,
            facets: Facets::new(WhiteSpace::Preserve),
        };
        let any = any_simple.clone();
        self.add_simple("anySimpleType", any);
        for (name, primitive) in PRIMITIVES {
            let white_space = match primitive {
                Primitive::String => WhiteSpace::Preserve,
                _ => WhiteSpace::Collapse,
            };
            let primitive = SimpleType {
                base: Components::ANY_SIMPLE_TYPE,
                variety: Variety::Atomic(primitive),
                facets: Facets::new(white_space),
                ..any_simple.clone()
            };
            self.add_simple(name, primitive);
        }
        for (name, base, white_space, lexical, reference) in STRINGS {
            let mut simple = self.derived_built_in(base);
            simple.facets.white_space = white_space;
            simple.lexical = lexical;
            simple.reference = reference;
            self.add_simple(name, simple);
        }
        for (name, item) in LISTS {
            let mut facets = Facets::new(WhiteSpace::Collapse);
            facets.min_length = Some(1);
            let list = SimpleType {
                base: Components::ANY_SIMPLE_TYPE,
                variety: Variety::List(self.derived_built_in(item).base),
                facets,
                ..any_simple.clone()
            };
            self.add_simple(name, list);
        }
        for (name, base, min, max) in INTEGERS {
            let mut simple = self.derived_built_in(base);
            simple.lexical = Lexical::Integer;
            simple.facets.fraction_digits = Some(0);
            let bound = |text: &str| {
                let value = Value::parse(Primitive::Decimal, text, &|_| Err(()))?;
                Some(Bound {
                    text: text.to_owned(),
                    value,
                    is_inclusive: true,
                    is_built_in: true,
                })
            };
            simple.facets.min = bound(min).or(simple.facets.min);
            simple.facets.max = bound(max).or(simple.facets.max);
            self.add_simple(name, simple);
        }
    }

    fn derived_built_in(&mut self, base: &str) -> SimpleType {
        let name = self.xsd_name(base);
        let base = self.built_in[&name];
        SimpleType {
            base,
            ..self.simple_type(base).clone()
        }
    }

    fn xsd_name(&mut self, local: &str) -> Name {
        Name {
            namespace: self.symbols.add(XSD),
            local: self.symbols.add(local),
        }
    }

    fn add_simple(&mut self, name: &str, simple: SimpleType) {
        self.add_built_in(name, |name| {
            Type::Simple(Box::new(SimpleType {
                name: Some(name),
                ..simple
            }))
        });
    }

    fn add_built_in(&mut self, name: &str, new: impl FnOnce(Name) -> Type) {
        let name = self.xsd_name(name);
        self.built_in.insert(name, TypeId(self.types.len()));
        self.types.push(Some(new(name)));
        self.type_places.push(None);
    }

    fn add_globals(&mut self, redefined: &[(usize, NodeId, usize)]) -> Result<()> {
        let sources = self.sources;
        for (index, source) in sources.iter().enumerate() {
            for &(_, element, _) in redefined.iter().filter(|(owner, ..)| *owner == index) {
                for child in source.document.element_children(element) {
                    let place = Place {
                        source: index,
                        node: child,
                    };
                    let Some((space, name)) = self.global(place) else {
                        continue;
                    };
                    let Some(original) = self.globals.insert((space, name), place) else {
                        return Err(
                            self.error(place, "There is nothing to redefine. [src-redefine]")
                        );
                    };
                    if original.source == index {
                        return self.fail(place, "It is redefined twice. [src-redefine]");
                    }
                    self.originals.insert(place, original);
                }
            }
            for child in source.document.element_children(source.root) {
                let place = Place {
                    source: index,
                    node: child,
                };
                let Some((space, name)) = self.global(place) else {
                    continue;
                };
                // The schema for schemas has the built-in types.
                if space == Space::Type && self.built_in.contains_key(&name) {
                    continue;
                }
                if self.globals.insert((space, name), place).is_some() {
                    let name = self.symbols.describe(name);
                    let what = space.describe();
                    let message = format!(
                        "A global {what} '{name}' does already exist. [sch-props-correct.2]"
                    );
                    return Err(self.error(place, &message));
                }
            }
        }
        Ok(())
    }

    fn global(&mut self, place: Place) -> Option<(Space, Name)> {
        let space = Space::of(self.kind(place)?)?;
        let name = self.attribute(place, "name")?;
        Some((space, self.target_name(place, &name)))
    }

    fn run(mut self) -> Result<Components> {
        let mut globals: Vec<_> = self
            .globals
            .iter()
            .map(|(key, place)| (*key, *place))
            .collect();
        // The order decides which error is reported.
        globals.sort_by_key(|(_, place)| (place.source, place.node.index()));
        let (mut types, mut elements, mut attributes) =
            (self.built_in.clone(), HashMap::new(), HashMap::new());
        for ((space, name), place) in globals {
            match space {
                Space::Type => {
                    types.insert(name, self.type_at(place));
                }
                Space::Element => {
                    elements.insert(name, self.element(place)?);
                }
                Space::Attribute => {
                    self.check_attribute_name(place, name)?;
                    attributes.insert(name, self.attribute_at(place)?);
                }
                Space::Group => {
                    self.group(place)?;
                }
                Space::AttributeGroup => {
                    self.attribute_group(place)?;
                }
                Space::Notation => {}
            }
        }
        // Types add the elements that they contain, and elements their types.
        let mut next = 0;
        while next < self.types.len() {
            self.ready(TypeId(next))?;
            next += 1;
        }
        self.add_element_values()?;
        self.resolve_references()?;
        self.add_members()?;
        let mut components = Components {
            symbols: self.symbols,
            types: self
                .types
                .into_iter()
                .map(|found| found.expect("all are compiled"))
                .collect(),
            elements: self.elements,
            constraints: self.constraints,
            global_types: types,
            global_elements: elements,
            global_attributes: attributes,
        };
        for index in 0..components.types.len() {
            let Some(particle) = self.particles.get(&TypeId(index)) else {
                continue;
            };
            if let Type::Complex(complex) = &mut components.types[index] {
                if let Content::Elements { model, .. } = &mut complex.content {
                    *model = Model::new(Some(particle));
                }
            }
            check_model(&components, index).map_err(|message| match self.type_places[index] {
                Some(place) => syntax::error(&self.sources[place.source], place.node, &message),
                None => SchemaError::new(message),
            })?;
        }
        Ok(components)
    }

    // Documents

    fn source(&self, place: Place) -> &'a Source {
        &self.sources[place.source]
    }

    fn kind(&self, place: Place) -> Option<&'a str> {
        local_name(&self.source(place).document, place.node)
    }

    fn attribute(&self, place: Place, name: &str) -> Option<String> {
        attribute(&self.source(place).document, place.node, name)
    }

    fn is_true(&self, place: Place, name: &str) -> bool {
        matches!(self.attribute(place, name).as_deref(), Some("true" | "1"))
    }

    /// The child elements but for annotations
    fn children(&self, place: Place) -> impl Iterator<Item = (&'a str, Place)> + 'a {
        let document = &self.source(place).document;
        document
            .element_children(place.node)
            .filter_map(move |node| {
                let name = local_name(document, node)?;
                (name != "annotation").then_some((name, Place { node, ..place }))
            })
    }

    fn child(&self, place: Place, names: &str) -> Option<Place> {
        self.children(place)
            .find(|(name, _)| names.split(' ').any(|wanted| wanted == *name))
            .map(|(_, child)| child)
    }

    fn error(&self, place: Place, message: &str) -> SchemaError {
        syntax::error(self.source(place), place.node, message)
    }

    fn fail<T>(&self, place: Place, message: &str) -> Result<T> {
        Err(self.error(place, message))
    }

    /// Marks a component as being compiled.
    fn enter(&mut self, place: Place) -> Result<()> {
        if !self.active.insert(place) {
            return self.fail(place, "It is defined by itself.");
        }
        if self.active.len() > MAX_DEPTH {
            return self.fail(place, "It is nested too deep.");
        }
        Ok(())
    }

    fn leave(&mut self, place: Place) {
        self.active.remove(&place);
    }

    // Names

    fn target_name(&mut self, place: Place, local: &str) -> Name {
        Name {
            namespace: self.symbols.add(&self.source(place).target),
            local: self.symbols.add(local),
        }
    }

    /// The name of a local element or attribute, by its `form`
    fn local_name(&mut self, place: Place, local: &str, default: &str) -> Name {
        let source = self.source(place);
        let form = self
            .attribute(place, "form")
            .or_else(|| attribute(&source.document, source.root, default));
        if form.as_deref() == Some("qualified") {
            self.target_name(place, local)
        } else {
            Name {
                namespace: Symbol::EMPTY,
                local: self.symbols.add(local),
            }
        }
    }

    /// The namespace of a prefix at an element. None if it has no definition.
    fn namespace(&self, place: Place, prefix: Option<&str>) -> Option<String> {
        let index = &self.namespaces[place.source];
        let found = index.search(place.node, prefix.map(str::as_bytes))?;
        Some(found.href.to_owned())
    }

    /// The name that a QName in a schema document refers to
    fn resolve(&mut self, place: Place, name: &str) -> Result<Name> {
        let source = self.source(place);
        let (prefix, local) = match name.split_once(':') {
            Some((prefix, local)) => (Some(prefix), local),
            None => (None, name),
        };
        let namespace = match self.namespace(place, prefix) {
            Some(namespace) => namespace,
            None if prefix.is_none() => String::new(),
            None => {
                let message = format!("The prefix of '{name}' has no definition. [src-qname.1.1]");
                return self.fail(place, &message);
            }
        };
        let namespace = match source.is_chameleon && namespace.is_empty() {
            true => source.target.clone(),
            false => namespace,
        };
        if namespace != source.target && namespace != XSD && !source.imports.contains(&namespace) {
            let message = format!("References to the namespace '{namespace}' are not allowed without an import. [src-resolve.4]");
            return self.fail(place, &message);
        }
        Ok(Name {
            namespace: self.symbols.add(&namespace),
            local: self.symbols.add(local),
        })
    }

    /// The global component that `name` refers to from `place`
    fn find(&mut self, place: Place, space: Space, name: &str) -> Result<Place> {
        let name = self.resolve(place, name)?;
        if let Some(original) = self.original(place, space, name) {
            return Ok(original);
        }
        self.globals.get(&(space, name)).copied().ok_or_else(|| {
            let message = format!(
                "'{}' does not resolve to a(n) {}. [src-resolve]",
                self.symbols.describe(name),
                space.describe()
            );
            self.error(place, &message)
        })
    }

    /// Within a redefinition, its own name is that of what it redefines.
    fn original(&mut self, place: Place, space: Space, name: Name) -> Option<Place> {
        if self.originals.is_empty() {
            return None;
        }
        let document = &self.source(place).document;
        let nodes = std::iter::once(place.node).chain(document.ancestors(place.node));
        for node in nodes {
            let component = Place { node, ..place };
            if let Some(&original) = self.originals.get(&component) {
                return (self.global(component) == Some((space, name))).then_some(original);
            }
        }
        None
    }

    fn find_type(&mut self, place: Place, name: &str) -> Result<TypeId> {
        let resolved = self.resolve(place, name)?;
        if let Some(&id) = self.built_in.get(&resolved) {
            return Ok(id);
        }
        let found = self.find(place, Space::Type, name)?;
        Ok(self.type_at(found))
    }

    // Types

    /// The type that an element defines. It is compiled later, or by `ready`.
    fn type_at(&mut self, place: Place) -> TypeId {
        *self.type_ids.entry(place).or_insert_with(|| {
            self.types.push(None);
            self.type_places.push(Some(place));
            TypeId(self.types.len() - 1)
        })
    }

    fn ready(&mut self, id: TypeId) -> Result<()> {
        if self.types[id.0].is_some() {
            return Ok(());
        }
        let place = self.type_places[id.0].expect("the others are compiled");
        self.enter(place)?;
        let compiled = match self.kind(place) {
            Some("simpleType") => Type::Simple(Box::new(self.simple_definition(place)?)),
            _ => Type::Complex(self.complex_definition(id, place)?),
        };
        self.leave(place);
        self.types[id.0] = Some(compiled);
        Ok(())
    }

    fn ready_simple(&mut self, place: Place, id: TypeId) -> Result<&SimpleType> {
        self.ready(id)?;
        match &self.types[id.0] {
            Some(Type::Simple(simple)) => Ok(simple),
            _ => Err(self.error(place, "It needs a simple type. [src-resolve]")),
        }
    }

    fn complex(&self, id: TypeId) -> Option<&ComplexType> {
        match &self.types[id.0] {
            Some(Type::Complex(complex)) => Some(complex),
            _ => None,
        }
    }

    fn derives(&self, derived: TypeId, base: TypeId, blocked: Methods) -> bool {
        derives(derived, base, blocked, |id| match &self.types[id.0] {
            Some(Type::Simple(simple)) => (simple.base, Methods::RESTRICTION, Some(simple)),
            Some(Type::Complex(complex)) => (complex.base, complex.method, None),
            None => unreachable!("the types of a derivation are compiled"),
        })
    }

    /// Reads `final` or `block`, or the default of the schema for it.
    fn methods(&self, place: Place, name: &str, default: &str) -> Methods {
        let source = self.source(place);
        let value = self
            .attribute(place, name)
            .or_else(|| attribute(&source.document, source.root, default))
            .unwrap_or_default();
        let method = |word: &str| match word {
            "restriction" => Methods::RESTRICTION,
            "extension" => Methods::EXTENSION,
            "substitution" => Methods::SUBSTITUTION,
            "list" => Methods::LIST,
            "union" => Methods::UNION,
            "#all" => Methods::ALL,
            _ => Methods::NONE,
        };
        value
            .split(' ')
            .fold(Methods::NONE, |all, word| all.and(method(word)))
    }

    /// The type that an attribute names or a child defines
    fn referred_type(&mut self, place: Place, name: &str) -> Result<Option<TypeId>> {
        let named = self.attribute(place, name);
        let defined = self.child(place, "simpleType complexType");
        match (named, defined) {
            (Some(_), Some(_)) => {
                let message = format!("It has both the attribute '{name}' and a type inside.");
                self.fail(place, &message)
            }
            (Some(named), None) => self.find_type(place, &named).map(Some),
            (None, Some(defined)) => Ok(Some(self.type_at(defined))),
            (None, None) => Ok(None),
        }
    }

    fn check_not_final(&self, place: Place, last: Methods, method: Methods) -> Result<()> {
        if last.contains(method) {
            return self.fail(place, "Its base type is final for this derivation.");
        }
        Ok(())
    }

    fn simple_definition(&mut self, place: Place) -> Result<SimpleType> {
        let name = self
            .attribute(place, "name")
            .map(|name| self.target_name(place, &name));
        let last = self.methods(place, "final", "finalDefault");
        let (kind, derivation) = self
            .children(place)
            .next()
            .expect("syntax::check found one");
        let new = |variety, facets| SimpleType {
            name,
            base: Components::ANY_SIMPLE_TYPE,
            variety,
            lexical: Lexical::Any,
            reference: None,
            last,
            facets,
        };
        match kind {
            "restriction" => {
                let base = self.base_of_restriction(derivation)?;
                if self.originals.contains_key(&place) {
                    self.check_redefinition(place, base)?;
                }
                let mut simple = self.restricted(derivation, base)?;
                simple.name = name;
                simple.last = last;
                Ok(simple)
            }
            "list" => {
                let item = self.referred_type(derivation, "itemType")?;
                let Some(item) = item else {
                    return self.fail(derivation, "It has no item type.");
                };
                let item_type = self.ready_simple(derivation, item)?.clone();
                self.check_not_final(derivation, item_type.last, Methods::LIST)?;
                if item == Components::ANY_SIMPLE_TYPE || self.has_list(item) {
                    return self.fail(derivation, "Its items can't be lists. [cos-list-of-atomic]");
                }
                Ok(new(Variety::List(item), Facets::new(WhiteSpace::Collapse)))
            }
            _ => {
                let mut members = Vec::new();
                for name in self
                    .attribute(derivation, "memberTypes")
                    .unwrap_or_default()
                    .split(' ')
                    .filter(|name| !name.is_empty())
                {
                    members.push(self.find_type(derivation, name)?);
                }
                for (_, child) in self.children(derivation) {
                    members.push(self.type_at(child));
                }
                if members.is_empty() {
                    return self.fail(derivation, "It has no member types.");
                }
                for &member in &members {
                    let member_type = self.ready_simple(derivation, member)?.clone();
                    self.check_not_final(derivation, member_type.last, Methods::UNION)?;
                }
                Ok(new(
                    Variety::Union(members),
                    Facets::new(WhiteSpace::Preserve),
                ))
            }
        }
    }

    fn base_of_restriction(&mut self, place: Place) -> Result<TypeId> {
        match self.referred_type(place, "base")? {
            Some(base) => Ok(base),
            None => self.fail(place, "It has no base type."),
        }
    }

    fn has_list(&self, id: TypeId) -> bool {
        match &self.simple_type(id).variety {
            Variety::List(_) => true,
            Variety::Union(members) => members.iter().any(|&member| self.has_list(member)),
            Variety::Any | Variety::Atomic(_) => false,
        }
    }

    fn check_redefinition(&mut self, place: Place, base: TypeId) -> Result<()> {
        let original = self.originals[&place];
        if self.type_ids.get(&original) == Some(&base) {
            return Ok(());
        }
        self.fail(
            place,
            "It doesn't derive from what it redefines. [src-redefine.5]",
        )
    }

    /// A simple type with the facets that are the children of `place`
    fn restricted(&mut self, place: Place, base: TypeId) -> Result<SimpleType> {
        let base_type = self.ready_simple(place, base)?.clone();
        self.check_not_final(place, base_type.last, Methods::RESTRICTION)?;
        if base == Components::ANY_SIMPLE_TYPE {
            return self.fail(
                place,
                "anySimpleType can't be restricted. [cos-st-restricts]",
            );
        }
        let facets = self.facets(place, base, &base_type)?;
        Ok(SimpleType {
            name: None,
            base,
            facets,
            last: Methods::NONE,
            ..base_type
        })
    }

    fn facets(&mut self, place: Place, base: TypeId, base_type: &SimpleType) -> Result<Facets> {
        let inherited = &base_type.facets;
        let mut facets = inherited.clone();
        let mut enumeration = Vec::new();
        let mut patterns = Vec::new();
        let mut seen: Vec<&'static str> = Vec::new();
        let known = |name: &str| FACETS.split_ascii_whitespace().find(|facet| *facet == name);
        for (name, child) in self.children(place) {
            let Some(facet) = known(name) else {
                continue;
            };
            if !is_applicable(facet, &base_type.variety) {
                let message = format!("The facet '{facet}' is not allowed for its base type.");
                return self.fail(child, &message);
            }
            if seen.contains(&facet) && !matches!(facet, "enumeration" | "pattern") {
                return self.fail(child, &format!("There is more than one facet '{facet}'."));
            }
            seen.push(facet);
            let text = raw_attribute(&self.source(child).document, child.node, "value");
            let text = text.expect("syntax::check found one");
            let bad = |message: &str| {
                let message = format!("The value '{text}' of the facet '{facet}' {message}");
                self.error(child, &message)
            };
            let collapsed = normalize(&text, WhiteSpace::Collapse);
            let count = || {
                let digits = collapsed.strip_prefix('+').unwrap_or(&collapsed);
                let is_count = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
                // A length that doesn't fit is one that no value has.
                is_count
                    .then(|| digits.parse().unwrap_or(usize::MAX))
                    .ok_or_else(|| bad("is not a count."))
            };
            let looser = || bad("allows more than that of the base type.");
            let is_less = |new: usize, old: Option<usize>| old.is_some_and(|old| new < old);
            let is_more = |new: usize, old: Option<usize>| old.is_some_and(|old| new > old);
            match facet {
                "length" => {
                    let new = count()?;
                    if inherited.length.is_some_and(|old| old != new) {
                        return Err(looser());
                    }
                    facets.length = Some(new);
                }
                "minLength" => {
                    let new = count()?;
                    if is_less(new, inherited.min_length) {
                        return Err(looser());
                    }
                    facets.min_length = Some(new);
                }
                "maxLength" => {
                    let new = count()?;
                    if is_more(new, inherited.max_length) {
                        return Err(looser());
                    }
                    facets.max_length = Some(new);
                }
                "totalDigits" => {
                    let new = count()?;
                    if new == 0 {
                        return Err(bad("is not positive."));
                    }
                    if is_more(new, inherited.total_digits) {
                        return Err(looser());
                    }
                    facets.total_digits = Some(new);
                }
                "fractionDigits" => {
                    let new = count()?;
                    if is_more(new, inherited.fraction_digits) {
                        return Err(looser());
                    }
                    facets.fraction_digits = Some(new);
                }
                "whiteSpace" => {
                    let new = match &*collapsed {
                        "preserve" => WhiteSpace::Preserve,
                        "replace" => WhiteSpace::Replace,
                        "collapse" => WhiteSpace::Collapse,
                        _ => return Err(bad("is not known.")),
                    };
                    if new < inherited.white_space {
                        return Err(looser());
                    }
                    facets.white_space = new;
                }
                "enumeration" => {
                    let namespaces = |prefix: Option<&str>| {
                        prefix_namespace(self.namespace(child, prefix), prefix)
                    };
                    let valid = simple::check(self, base, &text, &namespaces)
                        .map_err(|fault| bad(&format!("is not valid: {}", fault.message)))?;
                    if let Value::Name(Primitive::Notation, uri, local) = &valid.value {
                        let name = Name {
                            namespace: self.symbols.find(uri.as_deref().unwrap_or_default()),
                            local: self.symbols.find(local),
                        };
                        if !self.globals.contains_key(&(Space::Notation, name)) {
                            return Err(bad("is not a declared notation."));
                        }
                    }
                    enumeration.push((text.clone(), valid.value));
                }
                "pattern" => {
                    let pattern = Pattern::new(&text).map_err(|reason| {
                        bad(&format!("is not a regular expression: {reason}."))
                    })?;
                    patterns.push(pattern);
                }
                _ => {
                    let Variety::Atomic(primitive) = base_type.variety else {
                        unreachable!("bounds are for atomic types");
                    };
                    let value = (base_type.lexical != Lexical::Integer || !collapsed.contains('.'))
                        .then_some(&collapsed)
                        .and_then(|text| Value::parse(primitive, text, &|_| Err(())))
                        .ok_or_else(|| bad("is not a value of the base type."))?;
                    let bound = Bound {
                        text: collapsed.clone().into_owned(),
                        value,
                        is_inclusive: facet.ends_with("Inclusive"),
                        is_built_in: false,
                    };
                    let is_min = facet.starts_with("min");
                    let opposite = if is_min { "max" } else { "min" };
                    let same_end = seen[..seen.len() - 1]
                        .iter()
                        .any(|other| other[..3] == facet[..3] && other.ends_with("clusive"));
                    if same_end {
                        return Err(bad("is one of two for the same end of the range."));
                    }
                    let (old, other) = match is_min {
                        true => (&inherited.min, &inherited.max),
                        false => (&inherited.max, &inherited.min),
                    };
                    let wrong = if is_min {
                        Ordering::Less
                    } else {
                        Ordering::Greater
                    };
                    if let Some(old) = old {
                        let order = bound.value.compare(&old.value);
                        let is_wider = order == Some(Ordering::Equal)
                            && bound.is_inclusive
                            && !old.is_inclusive;
                        if order.is_none() || order == Some(wrong) || is_wider {
                            return Err(looser());
                        }
                    }
                    if other
                        .as_ref()
                        .is_some_and(|other| !is_range(&bound, other, wrong))
                    {
                        return Err(bad(&format!("is past the {opposite}imum.")));
                    }
                    simple::check(self, base, &text, &|_| Err(()))
                        .map_err(|fault| bad(&format!("is not valid: {}", fault.message)))?;
                    match is_min {
                        true => facets.min = Some(bound),
                        false => facets.max = Some(bound),
                    }
                }
            }
            let has_changed = match facet {
                "length" => facets.length != inherited.length,
                "minLength" => facets.min_length != inherited.min_length,
                "maxLength" => facets.max_length != inherited.max_length,
                "totalDigits" => facets.total_digits != inherited.total_digits,
                "fractionDigits" => facets.fraction_digits != inherited.fraction_digits,
                "whiteSpace" => facets.white_space != inherited.white_space,
                "minInclusive" | "minExclusive" => is_changed(&facets.min, &inherited.min),
                "maxInclusive" | "maxExclusive" => is_changed(&facets.max, &inherited.max),
                _ => false,
            };
            if has_changed && inherited.fixed.contains(&facet) {
                return Err(bad("changes a facet that is fixed."));
            }
            if self.is_true(child, "fixed") {
                facets.fixed.push(facet);
            }
        }
        if let (Some(min), Some(max)) = (&facets.min, &facets.max) {
            if !is_range(min, max, Ordering::Less) {
                return self.fail(place, "Its minimum is greater than its maximum.");
            }
        }
        if seen.contains(&"length") && (seen.contains(&"minLength") || seen.contains(&"maxLength"))
        {
            return self.fail(place, "It has both 'length' and a limit for it.");
        }
        let (min, max) = (facets.min_length, facets.max_length);
        let is_empty = |low: Option<usize>, high: Option<usize>| {
            low.zip(high).is_some_and(|(low, high)| low > high)
        };
        if is_empty(min, max) || is_empty(min, facets.length) || is_empty(facets.length, max) {
            return self.fail(place, "Its facets for the length contradict each other.");
        }
        if is_empty(facets.fraction_digits, facets.total_digits) {
            return self.fail(place, "It has more fractional digits than digits.");
        }
        if !enumeration.is_empty() {
            facets.enumeration = Some(enumeration);
        }
        if !patterns.is_empty() {
            facets.patterns.push(patterns);
        }
        Ok(facets)
    }

    fn complex_definition(&mut self, id: TypeId, place: Place) -> Result<ComplexType> {
        let mut complex = ComplexType {
            base: Components::ANY_TYPE,
            method: Methods::RESTRICTION,
            is_abstract: self.is_true(place, "abstract"),
            block: self.methods(place, "block", "blockDefault"),
            last: self.methods(place, "final", "finalDefault"),
            attributes: Attributes::default(),
            content: Content::Empty,
        };
        let mut is_mixed = self.is_true(place, "mixed");
        let Some(content) = self.child(place, "simpleContent complexContent") else {
            if self.originals.contains_key(&place) {
                self.check_redefinition(place, Components::ANY_TYPE)?;
            }
            let (attributes, _) = self.attribute_uses(place)?;
            complex.attributes = attributes;
            let particle = self.content_particle(place)?;
            complex.content = self.content(id, is_mixed, particle);
            return Ok(complex);
        };
        let (kind, derivation) = self
            .children(content)
            .next()
            .expect("syntax::check found one");
        complex.method = match kind {
            "extension" => Methods::EXTENSION,
            _ => Methods::RESTRICTION,
        };
        let base = self
            .attribute(derivation, "base")
            .expect("syntax::check found one");
        complex.base = self.find_type(derivation, &base)?;
        if self.originals.contains_key(&place) {
            self.check_redefinition(place, complex.base)?;
        }
        self.ready(complex.base)?;
        let last = match &self.types[complex.base.0] {
            Some(Type::Simple(simple)) => simple.last,
            Some(Type::Complex(complex)) => complex.last,
            None => unreachable!("it is ready"),
        };
        self.check_not_final(derivation, last, complex.method)?;

        let (own, prohibited) = self.attribute_uses(derivation)?;
        let inherited = self
            .complex(complex.base)
            .map(|base| base.attributes.clone())
            .unwrap_or_default();
        complex.attributes = match kind {
            "extension" => self.extended_attributes(derivation, own, inherited)?,
            _ => {
                let is_any_type = complex.base == Components::ANY_TYPE;
                self.restricted_attributes(derivation, own, inherited, &prohibited, is_any_type)?
            }
        };
        if self.kind(content) == Some("simpleContent") {
            complex.content =
                Content::Simple(self.simple_content(kind, derivation, complex.base)?);
            return Ok(complex);
        }
        if self.attribute(content, "mixed").is_some() {
            is_mixed = self.is_true(content, "mixed");
        }
        let own = self.content_particle(derivation)?;
        let Some(base) = self.complex(complex.base) else {
            return self.fail(derivation, "Its base type is not a complex type.");
        };
        let (base_is_mixed, base_is_empty) = match &base.content {
            Content::Empty => (false, true),
            Content::Simple(simple) if kind == "extension" && own.is_none() && !is_mixed => {
                complex.content = Content::Simple(*simple);
                return Ok(complex);
            }
            Content::Simple(_) => {
                return self.fail(derivation, "Its base type has simple content.");
            }
            Content::Elements { is_mixed, .. } => (*is_mixed, false),
        };
        if kind == "restriction" {
            if is_mixed && !base_is_mixed {
                return self.fail(
                    derivation,
                    "It has mixed content, but its base type doesn't.",
                );
            }
            let base = self.particles.get(&complex.base);
            let needs_content = base.is_some_and(|base| !base.is_emptiable());
            if own.is_none() && needs_content || own.is_some() && base_is_empty {
                let message = "It is no restriction of the content of its base type. [derivation-ok-restriction.5]";
                return self.fail(derivation, message);
            }
            complex.content = self.content(id, is_mixed, own);
            return Ok(complex);
        }
        // Without content of its own it has that of its base type.
        if own.is_some() || is_mixed {
            if !base_is_empty && is_mixed != base_is_mixed {
                let message =
                    "Only one of it and its base type has mixed content. [cos-ct-extends.1.4]";
                return self.fail(derivation, message);
            }
        } else {
            is_mixed = base_is_mixed;
        }
        let base = self.particles.get(&complex.base).cloned();
        let particle = match (base, own) {
            (Some(base), Some(own)) => {
                let is_all = |particle: &Particle| matches!(particle.term, Term::All(_));
                if is_all(&base) || is_all(&own) {
                    return self.fail(derivation, "An 'all' can't be extended. [cos-all-limited]");
                }
                self.count(derivation, &base)?;
                Some(Particle::once(Term::Sequence(Rc::new([base, own]))))
            }
            (base, own) => base.or(own),
        };
        complex.content = self.content(id, is_mixed, particle);
        Ok(complex)
    }

    /// The content for a particle. Its model is built at the end.
    fn content(&mut self, id: TypeId, is_mixed: bool, particle: Option<Particle>) -> Content {
        if particle.is_none() && !is_mixed {
            return Content::Empty;
        }
        if let Some(particle) = particle {
            self.particles.insert(id, particle);
        }
        Content::Elements {
            is_mixed,
            model: Model::new(None),
        }
    }

    fn simple_content(&mut self, kind: &str, place: Place, base: TypeId) -> Result<TypeId> {
        let base_content = match &self.types[base.0] {
            Some(Type::Simple(_)) => Some(base),
            Some(Type::Complex(complex)) => match &complex.content {
                Content::Simple(content) => Some(*content),
                _ => None,
            },
            None => unreachable!("it is ready"),
        };
        if kind == "extension" {
            return base_content
                .ok_or_else(|| self.error(place, "Its base type has no simple content."));
        }
        if self.complex(base).is_none() {
            return self.fail(place, "Its base type is not a complex type. [src-ct.2]");
        }
        let own = self.child(place, "simpleType").map(|own| self.type_at(own));
        if let Some(own) = own {
            self.ready(own)?;
        }
        let restricted = match (own, base_content) {
            (Some(own), Some(content)) => {
                if !self.derives(own, content, Methods::NONE) {
                    let message = "Its simple type doesn't derive from that of its base type.";
                    return self.fail(place, message);
                }
                own
            }
            (None, Some(content)) => content,
            (Some(own), None) => {
                let is_mixed = self.complex(base).is_some_and(|base| {
                    matches!(base.content, Content::Elements { is_mixed: true, .. })
                });
                let particle = self.particles.get(&base);
                if !is_mixed || particle.is_some_and(|particle| !particle.is_emptiable()) {
                    let message =
                        "The content of its base type is neither simple nor mixed and emptiable.";
                    return self.fail(place, message);
                }
                own
            }
            (None, None) => {
                return self.fail(place, "It has no simple type, and nor has its base type.");
            }
        };
        let has_facets = self
            .children(place)
            .any(|(name, _)| FACETS.split_ascii_whitespace().any(|facet| facet == name));
        if !has_facets {
            return Ok(restricted);
        }
        let simple = self.restricted(place, restricted)?;
        self.types.push(Some(Type::Simple(Box::new(simple))));
        self.type_places.push(None);
        Ok(TypeId(self.types.len() - 1))
    }

    // Attributes

    /// The attributes that the children of `place` declare, and those that they prohibit
    fn attribute_uses(&mut self, place: Place) -> Result<(Attributes, Vec<Name>)> {
        let mut found = Attributes::default();
        let mut prohibited = Vec::new();
        let mut group_wildcards = Vec::new();
        let mut own_wildcard = None;
        for (kind, child) in self.children(place) {
            match kind {
                "attribute" => {
                    let used = self.attribute_use(child)?;
                    if self.attribute(child, "use").as_deref() == Some("prohibited") {
                        prohibited.push(used.name);
                    } else {
                        found.uses.push(used);
                    }
                }
                "attributeGroup" => {
                    let name = self
                        .attribute(child, "ref")
                        .expect("syntax::check found one");
                    let group = self.find(child, Space::AttributeGroup, &name)?;
                    let group = self.attribute_group(group)?;
                    found.uses.extend(group.uses);
                    group_wildcards.extend(group.wildcard);
                }
                "anyAttribute" => own_wildcard = Some(self.wildcard(child)),
                _ => {}
            }
        }
        for wildcard in group_wildcards {
            own_wildcard = Some(match own_wildcard {
                None => wildcard,
                Some(own) => match own.namespaces.intersection(&wildcard.namespaces) {
                    Some(namespaces) => Wildcard { namespaces, ..own },
                    None => return self.fail(place, "Its wildcards have no intersection."),
                },
            });
        }
        found.wildcard = own_wildcard;
        self.check_uses(place, &found.uses)?;
        Ok((found, prohibited))
    }

    fn check_uses(&self, place: Place, uses: &[AttributeUse]) -> Result<()> {
        let mut names = HashSet::new();
        if let Some(twice) = uses.iter().find(|used| !names.insert(used.name)) {
            let name = self.symbols.describe(twice.name);
            return self.fail(place, &format!("It has the attribute '{name}' twice."));
        }
        let is_id = |used: &&AttributeUse| {
            self.simple_type(used.attribute.of_type).reference == Some(Reference::Id)
        };
        if uses.iter().filter(is_id).count() > 1 {
            return self.fail(
                place,
                "It has more than one attribute of type ID. [ct-props-correct.5]",
            );
        }
        Ok(())
    }

    fn attribute_group(&mut self, place: Place) -> Result<Attributes> {
        if let Some(group) = self.attribute_groups.get(&place) {
            return Ok(group.clone());
        }
        self.enter(place)?;
        let (group, prohibited) = self.attribute_uses(place)?;
        self.leave(place);
        // Without a reference to what it redefines, it has to be a restriction of that.
        if let Some(&original) = self.originals.get(&place) {
            if !self.attribute_groups.contains_key(&original) {
                let inherited = self.attribute_group(original)?;
                let own = group.clone();
                self.restricted_attributes(place, own, inherited, &prohibited, false)?;
            }
        }
        self.attribute_groups.insert(place, group.clone());
        Ok(group)
    }

    fn attribute_use(&mut self, place: Place) -> Result<AttributeUse> {
        let usage = self.attribute(place, "use");
        let is_required = usage.as_deref() == Some("required");
        if self.attribute(place, "default").is_some()
            && usage.is_some_and(|usage| usage != "optional")
        {
            return self.fail(
                place,
                "An attribute with a default value is optional. [src-attribute.2]",
            );
        }
        let (name, attribute) = match (self.attribute(place, "ref"), self.attribute(place, "name"))
        {
            (Some(reference), None) => {
                let is_own = |name| self.attribute(place, name).is_some();
                if is_own("type") || is_own("form") || self.child(place, "simpleType").is_some() {
                    return self.fail(
                        place,
                        "A reference can't have a type or a form. [src-attribute.3.2]",
                    );
                }
                let name = self.resolve(place, &reference)?;
                let found = self.find(place, Space::Attribute, &reference)?;
                let mut attribute = self.attribute_at(found)?;
                if let Some(own) = self.value_constraint(place, attribute.of_type)? {
                    let old = attribute.constraint.filter(|old| old.is_fixed);
                    if old.is_some_and(|old| !own.is_fixed || own.value != old.value) {
                        return self.fail(place, "It changes a fixed value. [au-props-correct.2]");
                    }
                    attribute.constraint = Some(own);
                }
                (name, attribute)
            }
            (None, Some(local)) => {
                let name = self.local_name(place, &local, "attributeFormDefault");
                self.check_attribute_name(place, name)?;
                (name, self.attribute_at(place)?)
            }
            _ => {
                return self.fail(
                    place,
                    "It needs one of 'ref' and 'name'. [src-attribute.3.1]",
                )
            }
        };
        Ok(AttributeUse {
            name,
            is_required,
            attribute,
        })
    }

    fn check_attribute_name(&self, place: Place, name: Name) -> Result<()> {
        if self.symbols.text(name.local) == "xmlns" || self.symbols.text(name.namespace) == XSI {
            return self.fail(place, "It can't be declared. [no-xmlns, no-xsi]");
        }
        Ok(())
    }

    fn attribute_at(&mut self, place: Place) -> Result<Attribute> {
        if let Some(attribute) = self.attributes.get(&place) {
            return Ok(attribute.clone());
        }
        let of_type = self.referred_type(place, "type")?;
        let of_type = of_type.unwrap_or(Components::ANY_SIMPLE_TYPE);
        self.ready_simple(place, of_type)?;
        let constraint = self.value_constraint(place, of_type)?;
        let attribute = Attribute {
            of_type,
            constraint,
        };
        self.attributes.insert(place, attribute.clone());
        Ok(attribute)
    }

    /// The `default` or `fixed` value of an attribute or element with a simple type
    fn value_constraint(&self, place: Place, of_type: TypeId) -> Result<Option<ValueConstraint>> {
        let Some((is_fixed, text)) = self.constraint_text(place)? else {
            return Ok(None);
        };
        if self.has_reference(of_type, Reference::Id) {
            return self.fail(
                place,
                "A value of type ID can't be given. [a-props-correct.3]",
            );
        }
        let namespaces =
            |prefix: Option<&str>| prefix_namespace(self.namespace(place, prefix), prefix);
        match simple::check(self, of_type, &text, &namespaces) {
            Ok(valid) => Ok(Some(ValueConstraint {
                is_fixed,
                text: valid.text,
                value: Some(valid.value),
            })),
            Err(fault) => self.fail(place, &fault.message),
        }
    }

    fn constraint_text(&self, place: Place) -> Result<Option<(bool, String)>> {
        let raw = |name| raw_attribute(&self.source(place).document, place.node, name);
        match (raw("default"), raw("fixed")) {
            (Some(_), Some(_)) => self.fail(
                place,
                "It has both a default and a fixed value. [src-attribute.1]",
            ),
            (Some(text), None) => Ok(Some((false, text))),
            (None, Some(text)) => Ok(Some((true, text))),
            (None, None) => Ok(None),
        }
    }

    fn has_reference(&self, id: TypeId, reference: Reference) -> bool {
        self.simple_type(id).reference == Some(reference)
    }

    fn wildcard(&mut self, place: Place) -> Wildcard {
        let target = self.symbols.add(&self.source(place).target);
        let namespace = self.attribute(place, "namespace");
        let namespaces = match namespace.as_deref() {
            None | Some("##any") => Namespaces::Any,
            Some("##other") => Namespaces::Not(target),
            Some(list) => Namespaces::Only(
                list.split(' ')
                    .filter(|word| !word.is_empty())
                    .map(|word| match word {
                        "##targetNamespace" => target,
                        "##local" => Symbol::EMPTY,
                        _ => self.symbols.add(word),
                    })
                    .collect(),
            ),
        };
        Wildcard {
            namespaces,
            process: match self.attribute(place, "processContents").as_deref() {
                Some("lax") => Process::Lax,
                Some("skip") => Process::Skip,
                _ => Process::Strict,
            },
        }
    }

    fn extended_attributes(
        &self,
        place: Place,
        own: Attributes,
        inherited: Attributes,
    ) -> Result<Attributes> {
        let mut uses = inherited.uses;
        uses.extend(own.uses);
        self.check_uses(place, &uses)?;
        let wildcard = match (own.wildcard, inherited.wildcard) {
            (Some(own), Some(base)) => match own.namespaces.union(&base.namespaces) {
                Some(namespaces) => Some(Wildcard { namespaces, ..own }),
                None => {
                    return self.fail(place, "Its wildcard has no union with that of its base.")
                }
            },
            (own, base) => own.or(base),
        };
        Ok(Attributes { uses, wildcard })
    }

    /// 3.4.6, "Derivation Valid (Restriction, Complex)", for attributes
    fn restricted_attributes(
        &self,
        place: Place,
        own: Attributes,
        inherited: Attributes,
        prohibited: &[Name],
        is_any_type: bool,
    ) -> Result<Attributes> {
        let mut uses = own.uses;
        let fail = |name: Name, message: &str| {
            let name = self.symbols.describe(name);
            self.fail(
                place,
                &format!("The attribute '{name}' {message} [derivation-ok-restriction]"),
            )
        };
        for used in &uses {
            let Some(base) = inherited.uses.iter().find(|base| base.name == used.name) else {
                let wildcard = inherited.wildcard.as_ref();
                if !wildcard.is_some_and(|any| any.namespaces.allow(used.name.namespace)) {
                    return fail(used.name, "is not in the base type.");
                }
                continue;
            };
            if base.is_required && !used.is_required {
                return fail(used.name, "is required in the base type.");
            }
            if !self.derives(
                used.attribute.of_type,
                base.attribute.of_type,
                Methods::NONE,
            ) {
                return fail(used.name, "has another type in the base type.");
            }
            if let Some(fixed) = base
                .attribute
                .constraint
                .as_ref()
                .filter(|old| old.is_fixed)
            {
                let own = used.attribute.constraint.as_ref();
                if !own.is_some_and(|own| own.is_fixed && own.value == fixed.value) {
                    return fail(used.name, "is fixed in the base type.");
                }
            }
        }
        let is_subset = match (&own.wildcard, &inherited.wildcard) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(own), Some(base)) => {
                own.namespaces.is_subset(&base.namespaces)
                    && (own.process <= base.process || is_any_type)
            }
        };
        if !is_subset {
            let message = "Its attribute wildcard allows more than that of its base type.";
            return self.fail(place, message);
        }
        for base in inherited.uses {
            if prohibited.contains(&base.name) {
                if base.is_required {
                    return fail(base.name, "is required in the base type.");
                }
            } else if !uses.iter().any(|used| used.name == base.name) {
                uses.push(base);
            }
        }
        self.check_uses(place, &uses)?;
        Ok(Attributes {
            uses,
            wildcard: own.wildcard,
        })
    }

    // Particles

    /// The particle of a type or derivation, None if there is no content.
    fn content_particle(&mut self, place: Place) -> Result<Option<Particle>> {
        let Some(child) = self.child(place, "group all choice sequence") else {
            return Ok(None);
        };
        let has_children = self.children(child).next().is_some();
        let can_be_nothing = match self.kind(child) {
            Some("all" | "sequence") => true,
            Some("choice") => self.attribute(child, "minOccurs").as_deref() == Some("0"),
            _ => false,
        };
        let particle = self.particle(child, true)?;
        Ok(particle.filter(|_| has_children || !can_be_nothing))
    }

    /// None if it can't occur
    fn particle(&mut self, place: Place, is_top: bool) -> Result<Option<Particle>> {
        let count = |name| {
            let text: String = self.attribute(place, name)?;
            // More than fits is more than any document has.
            Some(text.trim_start_matches('+').parse().unwrap_or(u32::MAX))
        };
        let min = count("minOccurs").unwrap_or(1);
        let max = match self.attribute(place, "maxOccurs").as_deref() {
            Some("unbounded") => None,
            _ => Some(count("maxOccurs").unwrap_or(1)),
        };
        if max.is_some_and(|max| max < min) {
            return self.fail(
                place,
                "Its minOccurs is greater than its maxOccurs. [p-props-correct.2.1]",
            );
        }
        let kind = self.kind(place).unwrap_or_default();
        let term = match kind {
            "element" => Term::Leaf(Leaf::Element(self.element(place)?)),
            "any" => Term::Leaf(Leaf::Wildcard(self.wildcard(place))),
            "group" => {
                let name = self
                    .attribute(place, "ref")
                    .expect("syntax::check found one");
                let group = self.find(place, Space::Group, &name)?;
                let is_original = self.originals.values().any(|original| *original == group);
                if is_original && (min, max) != (1, Some(1)) {
                    return self.fail(place, "It repeats what it redefines. [src-redefine.6.1.2]");
                }
                self.group(group)?
            }
            _ => self.compositor(kind, place)?,
        };
        let is_all = matches!(term, Term::All(_));
        if is_all && (!is_top || max != Some(1)) {
            return self.fail(
                place,
                "An 'all' can only be all of the content, once. [cos-all-limited]",
            );
        }
        let particle = Particle { min, max, term };
        self.count(place, &particle)?;
        Ok((max != Some(0)).then_some(particle))
    }

    fn compositor(&mut self, kind: &str, place: Place) -> Result<Term> {
        self.enter(place)?;
        let mut items = Vec::new();
        for (_, child) in self.children(place) {
            if let Some(particle) = self.particle(child, false)? {
                if kind == "all" && particle.max != Some(1) {
                    return self.fail(
                        child,
                        "In an 'all' an element occurs once. [cos-all-limited.2]",
                    );
                }
                items.push(particle);
            }
        }
        self.leave(place);
        let items = items.into();
        Ok(match kind {
            "all" => Term::All(items),
            "choice" => Term::Choice(items),
            _ => Term::Sequence(items),
        })
    }

    fn group(&mut self, place: Place) -> Result<Term> {
        self.enter(place)?;
        let (kind, child) = self
            .children(place)
            .next()
            .expect("syntax::check found one");
        let term = self.compositor(kind, child)?;
        self.leave(place);
        Ok(term)
    }

    fn count(&mut self, place: Place, particle: &Particle) -> Result<()> {
        self.particle_count += size(particle);
        if self.particle_count > MAX_PARTICLES {
            return self.fail(place, "The content is too large.");
        }
        Ok(())
    }

    // Elements

    fn element(&mut self, place: Place) -> Result<ElementId> {
        if let Some(&id) = self.element_ids.get(&place) {
            return Ok(id);
        }
        if let Some(reference) = self.attribute(place, "ref") {
            let document = &self.source(place).document;
            let is_own = |name: &&str| attribute(document, place.node, name).is_some();
            let others = [
                "name", "type", "default", "fixed", "nillable", "block", "form",
            ];
            if others.iter().any(is_own) || self.children(place).next().is_some() {
                return self.fail(
                    place,
                    "A reference can only have occurrences. [src-element.2.2]",
                );
            }
            let found = self.find(place, Space::Element, &reference)?;
            return self.element(found);
        }
        let Some(local) = self.attribute(place, "name") else {
            return self.fail(place, "It needs one of 'ref' and 'name'. [src-element.2.1]");
        };
        let document = &self.source(place).document;
        let parent = document.parent(place.node);
        let is_global = parent == Some(self.source(place).root);
        let name = match is_global {
            true => self.target_name(place, &local),
            false => self.local_name(place, &local, "elementFormDefault"),
        };
        self.enter(place)?;
        let head = match self.attribute(place, "substitutionGroup") {
            Some(head) => {
                let head = self.find(place, Space::Element, &head)?;
                Some(self.element(head)?)
            }
            None => None,
        };
        let of_type = match self.referred_type(place, "type")? {
            Some(of_type) => of_type,
            None => head.map_or(Components::ANY_TYPE, |head| self.elements[head.0].of_type),
        };
        self.leave(place);
        let id = ElementId(self.elements.len());
        if let Some((is_fixed, text)) = self.constraint_text(place)? {
            self.values.push((id, place, is_fixed, text));
        }
        self.element_ids.insert(place, id);
        self.elements.push(Element {
            name,
            of_type,
            is_abstract: self.is_true(place, "abstract"),
            is_nillable: self.is_true(place, "nillable"),
            block: self.methods(place, "block", "blockDefault"),
            last: self.methods(place, "final", "finalDefault"),
            constraint: None,
            head,
            members: Vec::new(),
            identity: Vec::new(),
        });
        for (kind, child) in self.children(place) {
            if matches!(kind, "unique" | "key" | "keyref") {
                let index = self.identity(kind, child)?;
                self.elements[id.0].identity.push(index);
            }
        }
        Ok(id)
    }

    fn add_element_values(&mut self) -> Result<()> {
        for (id, place, is_fixed, text) in std::mem::take(&mut self.values) {
            let of_type = self.elements[id.0].of_type;
            let simple = match &self.types[of_type.0] {
                Some(Type::Simple(_)) => Some(of_type),
                Some(Type::Complex(complex)) => match complex.content {
                    Content::Simple(simple) => Some(simple),
                    Content::Elements { is_mixed: true, .. } => None,
                    _ => {
                        return self
                            .fail(place, "Its type can't have a value. [cos-valid-default.2]")
                    }
                },
                None => unreachable!("all types are compiled"),
            };
            let constraint = match simple {
                Some(simple) => self.value_constraint(place, simple)?,
                None => {
                    let particle = self.particles.get(&of_type);
                    if particle.is_some_and(|particle| !particle.is_emptiable()) {
                        return self.fail(
                            place,
                            "Its type can't be without elements. [cos-valid-default.2]",
                        );
                    }
                    Some(ValueConstraint {
                        is_fixed,
                        text,
                        value: None,
                    })
                }
            };
            self.elements[id.0].constraint = constraint;
        }
        Ok(())
    }

    /// Finds the members of each substitution group (3.3.6, "Substitution Group").
    fn add_members(&mut self) -> Result<()> {
        let places: HashMap<ElementId, Place> = self
            .element_ids
            .iter()
            .map(|(&place, &id)| (id, place))
            .collect();
        for index in 0..self.elements.len() {
            let id = ElementId(index);
            let Some(head) = self.elements[index].head else {
                continue;
            };
            let of_type = self.elements[index].of_type;
            let first = &self.elements[head.0];
            if !self.derives(of_type, first.of_type, first.last) {
                let message = "Its type doesn't derive from that of the head of its substitution group. [e-props-correct.4]";
                return self.fail(places[&id], message);
            }
            let mut next = Some(head);
            while let Some(head) = next {
                let element = &self.elements[head.0];
                if self.is_substitutable(of_type, element.of_type, element.block) {
                    self.elements[head.0].members.push(id);
                }
                next = self.elements[head.0].head;
            }
        }
        Ok(())
    }

    /// 3.3.6, "Substitution Group OK (Transitive)"
    fn is_substitutable(&self, of_type: TypeId, head: TypeId, block: Methods) -> bool {
        let mut blocked = block;
        let mut used = Methods::NONE;
        let mut current = of_type;
        while current != head && current != Components::ANY_TYPE {
            let (parent, method) = match &self.types[current.0] {
                Some(Type::Complex(complex)) => (complex.base, complex.method),
                _ => (Components::ANY_TYPE, Methods::RESTRICTION),
            };
            used = used.and(method);
            current = parent;
            blocked = blocked.and(self.complex(current).map_or(Methods::NONE, |c| c.block));
        }
        !blocked.contains(Methods::SUBSTITUTION) && !blocked.contains(used)
    }

    // Identity constraints

    fn identity(&mut self, kind: &str, place: Place) -> Result<usize> {
        let name = self
            .attribute(place, "name")
            .expect("syntax::check found one");
        let name = self.target_name(place, &name);
        let index = self.constraints.len();
        if self.constraint_names.insert(name, index).is_some() {
            return self.fail(
                place,
                "An identity constraint with its name does already exist.",
            );
        }
        let mut selector = Vec::new();
        let mut fields = Vec::new();
        for (kind, child) in self.children(place) {
            let text = self
                .attribute(child, "xpath")
                .expect("syntax::check found one");
            let index = &self.namespaces[child.source];
            let resolve = |prefix: &str| {
                let found = index.search(child.node, Some(prefix.as_bytes()))?;
                Some(found.href.to_owned())
            };
            let is_field = kind == "field";
            let Some(paths) = identity::parse(&text, is_field, &mut self.symbols, resolve) else {
                let message =
                    format!("The XPath '{text}' is not one for constraints. [c-selector-xpath]");
                return self.fail(child, &message);
            };
            if is_field {
                fields.push(paths);
            } else {
                selector = paths;
            }
        }
        if kind == "keyref" {
            let refer = self
                .attribute(place, "refer")
                .expect("syntax::check found one");
            let refer = self.resolve(place, &refer)?;
            self.references.push((index, place, refer));
        }
        self.constraints.push(Constraint {
            name,
            kind: match kind {
                "key" => Kind::Key,
                _ => Kind::Unique,
            },
            selector,
            fields,
        });
        Ok(index)
    }

    fn resolve_references(&mut self) -> Result<()> {
        let references = std::mem::take(&mut self.references);
        let keyrefs: HashSet<usize> = references.iter().map(|(index, ..)| *index).collect();
        for (index, place, refer) in references {
            let key = self.constraint_names.get(&refer).copied();
            let Some(key) = key.filter(|key| !keyrefs.contains(key)) else {
                return self.fail(place, "It refers to no key. [src-resolve]");
            };
            if self.constraints[key].fields.len() != self.constraints[index].fields.len() {
                return self.fail(
                    place,
                    "Its key has another number of fields. [c-props-correct.2]",
                );
            }
            self.constraints[index].kind = Kind::Reference(key);
        }
        Ok(())
    }
}

/// For [`simple::check`], to which no namespace for no prefix isn't an error
pub(super) fn prefix_namespace(
    found: Option<String>,
    prefix: Option<&str>,
) -> std::result::Result<Option<String>, ()> {
    match found.filter(|namespace| !namespace.is_empty()) {
        None if prefix.is_some() => Err(()),
        found => Ok(found),
    }
}

fn is_applicable(facet: &str, variety: &Variety) -> bool {
    use Primitive::{AnyUri, Base64Binary, Boolean, Decimal, HexBinary, Notation, QName, String};
    match (facet, variety) {
        ("pattern", _) => true,
        ("enumeration", variety) => *variety != Variety::Atomic(Boolean),
        (_, Variety::Union(_) | Variety::Any) => false,
        ("whiteSpace", _) => true,
        ("length" | "minLength" | "maxLength", Variety::List(_)) => true,
        (_, Variety::List(_)) => false,
        ("length" | "minLength" | "maxLength", Variety::Atomic(primitive)) => matches!(
            primitive,
            String | AnyUri | HexBinary | Base64Binary | QName | Notation
        ),
        ("totalDigits" | "fractionDigits", Variety::Atomic(primitive)) => *primitive == Decimal,
        (_, Variety::Atomic(primitive)) => !matches!(
            primitive,
            String | Boolean | AnyUri | HexBinary | Base64Binary | QName | Notation
        ),
    }
}

/// Whether two bounds, the first of which should be `wanted` than the second, have a value
/// between them.
fn is_range(bound: &Bound, other: &Bound, wanted: Ordering) -> bool {
    match bound.value.compare(&other.value) {
        Some(Ordering::Equal) => bound.is_inclusive == other.is_inclusive,
        order => order == Some(wanted),
    }
}

fn is_changed(new: &Option<Bound>, old: &Option<Bound>) -> bool {
    match (new, old) {
        (Some(new), Some(old)) => new.value != old.value || new.is_inclusive != old.is_inclusive,
        _ => true,
    }
}

fn size(particle: &Particle) -> usize {
    match &particle.term {
        Term::Leaf(_) => 1,
        Term::Sequence(items) | Term::Choice(items) | Term::All(items) => {
            items.iter().map(size).sum::<usize>() + 1
        }
    }
}

/// Checks that children have one declaration each (3.8.6): the same name always has
/// the same type, and no two particles could take the same child.
fn check_model(components: &Components, index: usize) -> std::result::Result<(), String> {
    let Type::Complex(ComplexType {
        content: Content::Elements { model, .. },
        ..
    }) = &components.types[index]
    else {
        return Ok(());
    };
    let mut types = HashMap::new();
    for id in model.elements() {
        let element = &components.elements[id.0];
        for id in std::iter::once(&id).chain(&element.members) {
            let element = &components.elements[id.0];
            if *types.entry(element.name).or_insert(element.of_type) != element.of_type {
                let name = components.symbols.describe(element.name);
                return Err(format!(
                    "The content has elements '{name}' of different types. [cos-element-consistent]"
                ));
            }
        }
    }
    match model.ambiguity(components) {
        Some(name) => Err(format!(
            "The content model is not determinist at '{name}'. [cos-nonambig]"
        )),
        None => Ok(()),
    }
}
