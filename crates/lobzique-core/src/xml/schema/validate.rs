//! Validates a document (XSD 1.0, part 1, "Schema-Validity Assessment"). It walks the
//! tree without recursion, and after an error in the children of an element it skips
//! the rest of them, as libxml2 does.

use super::compile::prefix_namespace;
use super::components::{
    describe, Attributes, Components, Content, ElementId, Methods, Process, Type, TypeId,
    ValueConstraint, XSI,
};
use super::content::{find_name, Match, Model, Position};
use super::identity::Values;
use super::simple::{self, normalize, Reference, Valid, WhiteSpace};
use super::value::{Primitive, Value};
use super::{code, shown, Fault, Violation, MAX_VIOLATIONS};
use crate::dom::{Document, NamespaceIndex, NodeId, NodeKind};
use crate::xml::cursor::{is_space, Cursor};
use crate::xml::dtd::{Dtd, Entity};
use std::borrow::Cow;
use std::collections::HashSet;

const XMLNS: &str = "http://www.w3.org/2000/xmlns/";

pub(super) fn validate(components: &Components, document: &Document) -> Vec<Violation> {
    let mut walk = Walk {
        components,
        document,
        namespaces: NamespaceIndex::new(document),
        violations: Vec::new(),
        ids: HashSet::new(),
        id_references: Vec::new(),
        values: (!components.constraints.is_empty()).then(Values::default),
        dtd: None,
    };
    match document.element_children(NodeId::DOCUMENT).next() {
        Some(root) => walk.tree(root),
        None => walk.violations.push(Violation {
            node: None,
            code: code::NO_ROOT,
            message: "The document has no document element.".to_owned(),
        }),
    }
    walk.violations
}

struct Walk<'a> {
    components: &'a Components,
    document: &'a Document,
    namespaces: NamespaceIndex<'a>,
    violations: Vec<Violation>,
    ids: HashSet<String>,
    /// Each with the element and attribute that has it
    id_references: Vec<(String, NodeId, Option<String>)>,
    /// None if the schema has no identity constraints
    values: Option<Values>,
    /// Read when a value is of type `ENTITY`
    dtd: Option<Dtd>,
}

/// An open element
struct Frame<'a> {
    node: NodeId,
    declaration: Option<ElementId>,
    body: Body<'a>,
    /// The text so far, unless the body doesn't need it
    text: String,
    has_text: bool,
    has_elements: bool,
    /// There was an error in the content.
    is_broken: bool,
    first_table: usize,
}

enum Body<'a> {
    /// Whether the type would have a simple value
    Nilled(bool),
    Empty,
    /// The type, and whether it is that of the element or of its content
    Simple(TypeId, bool),
    Elements {
        is_mixed: bool,
        model: &'a Model,
        position: Position,
    },
}

/// What the parent says about an element
enum Expected {
    Root,
    Declared(ElementId),
    Any(Process),
}

struct Attribute<'a> {
    id: NodeId,
    namespace: &'a str,
    local: &'a str,
    value: Cow<'a, str>,
}

impl<'a> Walk<'a> {
    fn tree(&mut self, root: NodeId) {
        let mut frames: Vec<Frame<'a>> = Vec::new();
        frames.extend(self.open(root, &Expected::Root));
        let mut next = frames.last().and_then(|_| self.document.first_child(root));
        while let Some(frame) = frames.last_mut() {
            if self.violations.len() >= MAX_VIOLATIONS {
                self.violations.truncate(MAX_VIOLATIONS);
                return;
            }
            let Some(child) = next else {
                next = self.document.next_sibling(frame.node);
                let frame = frames.pop().expect("it is the last one");
                self.close(frame);
                continue;
            };
            next = self.document.next_sibling(child);
            match self.document.node_kind(child) {
                NodeKind::Element(_) => {
                    let Some(expected) = self.child(frame, child) else {
                        continue;
                    };
                    if let Some(frame) = self.open(child, &expected) {
                        frames.push(frame);
                        next = self.document.first_child(child);
                    }
                }
                NodeKind::Text(text) | NodeKind::CData(text) if !text.is_empty() => {
                    self.text(frame, text);
                }
                // Its text is unknown, so nothing says that it is valid.
                NodeKind::EntityReference(name) => {
                    let name = String::from_utf8_lossy(name);
                    self.violations.push(Violation {
                        node: Some(frame.node),
                        code: code::INTERNAL,
                        message: format!("The entity '{}' is not loaded.", shown(&name)),
                    });
                }
                _ => {}
            }
        }
        for (id, node, attribute) in std::mem::take(&mut self.id_references) {
            if !self.ids.contains(&id) {
                let message = format!("'{}' is not an ID in the document.", shown(&id));
                self.report(
                    node,
                    attribute.as_deref(),
                    Fault::new(code::REFERENCE, message),
                );
            }
        }
        self.violations.truncate(MAX_VIOLATIONS);
    }

    fn report(&mut self, node: NodeId, attribute: Option<&str>, fault: Fault) {
        let (namespace, local) = self.name(node);
        let name = describe(&shown(namespace), &shown(local));
        let attribute = match attribute {
            Some(attribute) => format!(", attribute '{attribute}'"),
            None => String::new(),
        };
        self.violations.push(Violation {
            node: Some(node),
            code: fault.code,
            message: format!("Element '{name}'{attribute}: {}", fault.message),
        });
    }

    fn name(&self, element: NodeId) -> (&'a str, &'a str) {
        let namespace = self.document.namespace(element);
        let local = self.document.node_name(element).unwrap_or_default();
        (
            namespace.map_or("", |namespace| namespace.href),
            std::str::from_utf8(local).expect("names are UTF-8"),
        )
    }

    /// The namespace of a prefix in a value
    fn namespace(&self, node: NodeId, prefix: Option<&str>) -> Result<Option<String>, ()> {
        let found = self.namespaces.search(node, prefix.map(str::as_bytes));
        prefix_namespace(found.map(|namespace| namespace.href.to_owned()), prefix)
    }

    fn check(&mut self, node: NodeId, id: TypeId, text: &str) -> Result<Valid, Fault> {
        let namespaces = |prefix: Option<&str>| self.namespace(node, prefix);
        let valid = simple::check(self.components, id, text, &namespaces)?;
        for (reference, text) in &valid.references {
            let is_known = match reference {
                Reference::Id => self.ids.insert(text.clone()),
                // These are checked at the end.
                Reference::IdRef => true,
                Reference::Entity => self.is_unparsed_entity(text),
            };
            if !is_known {
                let name = if *reference == Reference::Id {
                    "ID"
                } else {
                    "ENTITY"
                };
                let text = shown(text);
                let message =
                    format!("'{text}' is not a valid value of the atomic type 'xs:{name}'.");
                return Err(Fault::new(code::DATATYPE, message));
            }
        }
        Ok(valid)
    }

    fn note_references(&mut self, valid: &Valid, node: NodeId, attribute: Option<&str>) {
        for (reference, id) in &valid.references {
            if *reference == Reference::IdRef {
                let attribute = attribute.map(str::to_owned);
                self.id_references.push((id.clone(), node, attribute));
            }
        }
    }

    fn is_unparsed_entity(&mut self, name: &str) -> bool {
        let document = self.document;
        let dtd = self.dtd.get_or_insert_with(|| {
            let mut dtd = Dtd::default();
            let doctype = document.doctype().map(|id| document.node_kind(id));
            if let Some(NodeKind::Doctype(doctype)) = doctype {
                let subset = doctype.internal_subset.as_deref().unwrap_or_default();
                let text = format!(" x [{}]>", String::from_utf8_lossy(subset));
                // A subset that was edited can be malformed. Then only what is before counts.
                let _ = dtd.doctype(&mut Cursor::new(&text, 0));
            }
            dtd
        });
        matches!(dtd.entity(name), Some(Entity::Unparsed))
    }

    // Content

    fn text(&mut self, frame: &mut Frame<'a>, text: &[u8]) {
        frame.has_text = true;
        match &frame.body {
            Body::Elements {
                is_mixed: false, ..
            } => {
                if !frame.is_broken && !text.iter().all(|&byte| is_space(byte)) {
                    frame.is_broken = true;
                    let message = "Character content other than whitespace is not allowed because the content type is 'element-only'.";
                    self.report(frame.node, None, Fault::new(code::TEXT, message));
                }
            }
            Body::Nilled(_) | Body::Empty => {}
            Body::Simple(..) | Body::Elements { .. } => {
                let is_fixed = |id: ElementId| self.components.elements[id.0].constraint.is_some();
                if matches!(frame.body, Body::Simple(..)) || frame.declaration.is_some_and(is_fixed)
                {
                    crate::work::add(text.len());
                    frame.text.push_str(&String::from_utf8_lossy(text));
                }
            }
        }
    }

    /// Whether a child is to be validated, and as what
    fn child(&mut self, frame: &mut Frame<'a>, child: NodeId) -> Option<Expected> {
        frame.has_elements = true;
        if frame.is_broken {
            return None;
        }
        let (namespace, local) = self.name(child);
        let (node, fault) = match &mut frame.body {
            Body::Nilled(_) => return None,
            Body::Empty => {
                let message = "Element content is not allowed, because the content type is empty.";
                (frame.node, Fault::new(code::NOT_EMPTY, message))
            }
            Body::Simple(_, true) => {
                let message =
                    "Element content is not allowed, because the type definition is simple.";
                (
                    frame.node,
                    Fault::new(code::ELEMENT_IN_SIMPLE_TYPE, message),
                )
            }
            Body::Simple(_, false) => {
                let message = "Element content is not allowed, because the content type is a simple type definition.";
                (
                    frame.node,
                    Fault::new(code::ELEMENT_IN_SIMPLE_CONTENT, message),
                )
            }
            Body::Elements {
                model, position, ..
            } => {
                let name = find_name(self.components, namespace, local);
                match model.advance(self.components, position, name) {
                    Some(Match::Element(id)) => return Some(Expected::Declared(id)),
                    Some(Match::Wildcard(wildcard)) if wildcard.process == Process::Skip => {
                        return None
                    }
                    Some(Match::Wildcard(wildcard)) => {
                        return Some(Expected::Any(wildcard.process))
                    }
                    None => {
                        let expected = expectation(self.components, model, position);
                        let message = format!("This element is not expected.{expected}");
                        (child, Fault::new(code::CONTENT, message))
                    }
                }
            }
        };
        frame.is_broken = true;
        self.report(node, None, fault);
        None
    }

    fn close(&mut self, frame: Frame<'a>) {
        let node = frame.node;
        let constraint = frame
            .declaration
            .and_then(|id| self.components.elements[id.0].constraint.as_ref());
        let mut value = None;
        let mut fault = None;
        match &frame.body {
            _ if frame.is_broken => {}
            Body::Nilled(_) => {
                if frame.has_text || frame.has_elements {
                    let message = "Neither character nor element content is allowed, because the element was 'nilled'.";
                    fault = Some(Fault::new(code::NILLED_CONTENT, message));
                }
            }
            Body::Empty => {
                if frame.has_text {
                    let message =
                        "Character content is not allowed, because the content type is empty.";
                    fault = Some(Fault::new(code::NOT_EMPTY, message));
                }
            }
            Body::Simple(id, _) => {
                let given = constraint.filter(|_| !frame.has_text);
                let text = given.map_or(&frame.text, |given| &given.text);
                match self.check(node, *id, text) {
                    Ok(valid) => {
                        self.note_references(&valid, node, None);
                        fault = constraint
                            .filter(|constraint| {
                                constraint.is_fixed && constraint.value.as_ref() != Some(&valid.value)
                            })
                            .map(|fixed| {
                                let message = format!(
                                    "The actual value '{}' does not match the fixed value constraint '{}'.",
                                    shown(&valid.text),
                                    shown(&fixed.text)
                                );
                                Fault::new(code::FIXED_VALUE, message)
                            });
                        value = Some(valid.value);
                    }
                    Err(found) => fault = Some(found),
                }
            }
            Body::Elements {
                model, position, ..
            } => {
                if !model.can_end(position) {
                    let expected = expectation(self.components, model, position);
                    let message = format!("Missing child element(s).{expected}");
                    fault = Some(Fault::new(code::CONTENT, message));
                } else if let Some(fixed) = constraint.filter(|fixed| fixed.is_fixed) {
                    fault = mixed_fault(&frame, fixed);
                }
            }
        }
        if let Some(fault) = fault {
            self.report(node, None, fault);
        }
        if self.values.is_some() {
            self.check_identity(&frame, value);
        }
    }

    fn check_identity(&mut self, frame: &Frame<'a>, value: Option<Value>) {
        let Some(values) = &mut self.values else {
            return;
        };
        values.nodes.insert(frame.node, value);
        if matches!(frame.body, Body::Nilled(true)) {
            values.nilled.insert(frame.node);
        }
        let Some(declaration) = frame.declaration else {
            return;
        };
        let constraints = &self.components.elements[declaration.0].identity;
        if constraints.is_empty() {
            return;
        }
        let problems = values.check(
            self.components,
            self.document,
            frame.node,
            constraints,
            frame.first_table,
        );
        for problem in problems {
            if self.violations.len() >= MAX_VIOLATIONS {
                return;
            }
            self.report(
                problem.node,
                None,
                Fault::new(code::IDENTITY, problem.message),
            );
        }
    }

    // Elements

    /// Checks what can be checked at a start tag. None if the content isn't to be checked.
    fn open(&mut self, node: NodeId, expected: &Expected) -> Option<Frame<'a>> {
        let components = self.components;
        let (namespace, local) = self.name(node);
        let global = || {
            let name = find_name(components, namespace, local);
            components.global_elements.get(&name).copied()
        };
        let declaration = match expected {
            Expected::Declared(id) => Some(*id),
            Expected::Root | Expected::Any(_) => global(),
        };
        if declaration.is_none() {
            let fault = match expected {
                Expected::Root => Some(Fault::new(
                    code::UNDECLARED,
                    "No matching global declaration available for the validation root.",
                )),
                Expected::Any(Process::Strict) => Some(Fault::new(
                    code::UNDECLARED,
                    "No matching global element declaration available, but demanded by the strict wildcard.",
                )),
                _ => None,
            };
            // An `xsi:type` doesn't help. Otherwise whoever sends a document would decide
            // what it is valid as.
            if let Some(fault) = fault {
                self.report(node, None, fault);
                return None;
            }
        }
        let element = declaration.map(|id| &components.elements[id.0]);
        if element.is_some_and(|element| element.is_abstract) {
            let message = "The element declaration is abstract.";
            self.report(node, None, Fault::new(code::ABSTRACT_ELEMENT, message));
            return None;
        }

        let document = self.document;
        let (xsi, attributes): (Vec<_>, Vec<_>) = document
            .attributes(node)
            .iter()
            .filter_map(|&id| match document.node_kind(id) {
                NodeKind::Attribute(attribute) => Some(Attribute {
                    id,
                    namespace: &attribute.name.ns,
                    local: &attribute.name.local,
                    value: String::from_utf8_lossy(&attribute.value),
                }),
                _ => None,
            })
            .filter(|attribute| attribute.namespace != XMLNS)
            .partition(|attribute| {
                attribute.namespace == XSI
                    && matches!(
                        attribute.local,
                        "type" | "nil" | "schemaLocation" | "noNamespaceSchemaLocation"
                    )
            });
        if let Some(values) = &mut self.values {
            for attribute in &xsi {
                let value = Value::String(attribute.value.clone().into_owned());
                values.nodes.insert(attribute.id, Some(value));
            }
        }
        let special = |name: &str| {
            let found = xsi.iter().find(|attribute| attribute.local == name)?;
            Some(normalize(&found.value, WhiteSpace::Collapse))
        };

        let mut is_nilled = false;
        if let Some(value) = special("nil") {
            let fault = match &*value {
                "true" | "1" | "false" | "0"
                    if element.is_some_and(|element| !element.is_nillable) =>
                {
                    let message = "The element is not 'nillable'.";
                    Some(Fault::new(code::NOT_NILLABLE, message))
                }
                "true" | "1" => {
                    // Without a declaration it has no meaning.
                    is_nilled = element.is_some();
                    element
                        .and_then(|element| element.constraint.as_ref())
                        .filter(|constraint| constraint.is_fixed)
                        .map(|_| {
                            let message = "The element cannot be 'nilled', because there is a fixed value constraint defined for it.";
                            Fault::new(code::NILLED_FIXED, message)
                        })
                }
                "false" | "0" => None,
                _ => {
                    let value = shown(&value);
                    let message =
                        format!("'{value}' is not a valid value of the atomic type 'xs:boolean'.");
                    let name = describe(XSI, "nil");
                    self.report(node, Some(&name), Fault::new(code::DATATYPE, message));
                    None
                }
            };
            if let Some(fault) = fault {
                self.report(node, None, fault);
            }
        }

        let declared = element.map_or(Components::ANY_TYPE, |element| element.of_type);
        let block = element.map_or(Methods::NONE, |element| element.block);
        let mut of_type = declared;
        if let Some(name) = special("type") {
            match self.instance_type(node, &name, declared, block) {
                Ok(found) => of_type = found,
                Err(fault) => {
                    let name = describe(XSI, "type");
                    self.report(node, Some(&name), fault);
                    return None;
                }
            }
        }

        let body = match &components.types[of_type.0] {
            Type::Complex(complex) if complex.is_abstract => {
                let message = "The type definition is abstract.";
                self.report(node, None, Fault::new(code::ABSTRACT_TYPE, message));
                return None;
            }
            Type::Complex(complex) => {
                self.attributes(node, &attributes, &complex.attributes);
                match &complex.content {
                    Content::Empty => Body::Empty,
                    Content::Simple(id) => Body::Simple(*id, false),
                    Content::Elements { is_mixed, model } => Body::Elements {
                        is_mixed: *is_mixed,
                        position: model.start(),
                        model,
                    },
                }
            }
            Type::Simple(_) => {
                for attribute in &attributes {
                    self.report_not_allowed(node, attribute, code::ATTRIBUTE_OF_SIMPLE_TYPE);
                }
                Body::Simple(of_type, true)
            }
        };
        Some(Frame {
            node,
            declaration,
            body: match body {
                _ if !is_nilled => body,
                body => Body::Nilled(matches!(body, Body::Simple(..))),
            },
            text: String::new(),
            has_text: false,
            has_elements: false,
            is_broken: false,
            first_table: self.values.as_ref().map_or(0, Values::table_count),
        })
    }

    /// The type that `xsi:type` names, if it may be in place of the declared one.
    fn instance_type(
        &self,
        node: NodeId,
        text: &str,
        declared: TypeId,
        block: Methods,
    ) -> Result<TypeId, Fault> {
        let namespaces = |prefix: Option<&str>| self.namespace(node, prefix);
        let Some(Value::Name(_, namespace, local)) =
            Value::parse(Primitive::QName, text, &namespaces)
        else {
            let nothing = |_: Option<&str>| Ok(None);
            let is_name = Value::parse(Primitive::QName, text, &nothing).is_some();
            let text = shown(text);
            let message = match is_name {
                true => format!(
                    "The QName value '{text}' has no corresponding namespace declaration in scope."
                ),
                false => format!("'{text}' is not a valid value of the atomic type 'xs:QName'."),
            };
            return Err(Fault::new(code::DATATYPE, message));
        };
        let namespace = namespace.unwrap_or_default();
        let name = find_name(self.components, &namespace, &local);
        let shown_name = describe(&shown(&namespace), &shown(&local));
        let Some(&found) = self.components.global_types.get(&name) else {
            let message =
                format!("The QName value '{shown_name}' of the xsi:type attribute does not resolve to a type definition.");
            return Err(Fault::new(code::TYPE_UNKNOWN, message));
        };
        let blocked = match &self.components.types[declared.0] {
            Type::Complex(complex) => block.and(complex.block),
            Type::Simple(_) => block,
        };
        if !self.components.derives(found, declared, blocked) {
            let message = format!("The type definition '{shown_name}', specified by xsi:type, is blocked or not validly derived from the type definition of the element declaration.");
            return Err(Fault::new(code::TYPE_NOT_DERIVED, message));
        }
        Ok(found)
    }

    fn report_not_allowed(&mut self, node: NodeId, attribute: &Attribute, code: i32) {
        let name = describe(&shown(attribute.namespace), &shown(attribute.local));
        let message = format!("The attribute '{name}' is not allowed.");
        self.report(node, Some(&name), Fault::new(code, message));
    }

    fn attributes(&mut self, node: NodeId, given: &[Attribute], declared: &'a Attributes) {
        let mut found = HashSet::new();
        let mut wildcard_ids = 0;
        for attribute in given {
            let name = find_name(self.components, attribute.namespace, attribute.local);
            let shown_name = describe(&shown(attribute.namespace), &shown(attribute.local));
            let used = declared.uses.iter().find(|used| used.name == name);
            let declaration = match (used, &declared.wildcard) {
                (Some(used), _) => {
                    found.insert(name);
                    &used.attribute
                }
                (None, Some(wildcard)) if wildcard.namespaces.allow(name.namespace) => {
                    let global = self.components.global_attributes.get(&name);
                    match (global, wildcard.process) {
                        (_, Process::Skip) | (None, Process::Lax) => continue,
                        (Some(global), _) => {
                            let of_type = self.components.simple(global.of_type);
                            let is_id = |of_type: &simple::SimpleType| {
                                of_type.reference == Some(Reference::Id)
                            };
                            wildcard_ids += usize::from(of_type.is_some_and(is_id));
                            global
                        }
                        (None, Process::Strict) => {
                            let message = "No matching global attribute declaration available, but demanded by the strict wildcard.";
                            let fault = Fault::new(code::WILDCARD, message);
                            self.report(node, Some(&shown_name), fault);
                            continue;
                        }
                    }
                }
                _ => {
                    let code = match declared.wildcard {
                        Some(_) => code::ATTRIBUTE_NOT_IN_WILDCARD,
                        None => code::ATTRIBUTE,
                    };
                    self.report_not_allowed(node, attribute, code);
                    continue;
                }
            };
            let valid = match self.check(node, declaration.of_type, &attribute.value) {
                Ok(valid) => valid,
                Err(fault) => {
                    self.report(node, Some(&shown_name), fault);
                    continue;
                }
            };
            let constraint = declaration.constraint.as_ref();
            if let Some(fixed) = constraint.filter(|fixed| fixed.is_fixed) {
                if fixed.value.as_ref() != Some(&valid.value) {
                    let message = format!(
                        "The value '{}' does not match the fixed value constraint '{}'.",
                        shown(&attribute.value),
                        shown(&fixed.text)
                    );
                    self.report(
                        node,
                        Some(&shown_name),
                        Fault::new(code::FIXED_ATTRIBUTE, message),
                    );
                }
            }
            self.note_references(&valid, node, Some(&shown_name));
            if let Some(values) = &mut self.values {
                values.nodes.insert(attribute.id, Some(valid.value));
            }
        }
        let is_declared_id = |used: &super::components::AttributeUse| {
            let of_type = self.components.simple(used.attribute.of_type);
            of_type.is_some_and(|of_type| of_type.reference == Some(Reference::Id))
        };
        if wildcard_ids > 1 || wildcard_ids > 0 && declared.uses.iter().any(is_declared_id) {
            let message = "It has more than one attribute of type 'xs:ID'.";
            self.report(node, None, Fault::new(code::SEVERAL_IDS, message));
        }
        for used in &declared.uses {
            if found.contains(&used.name) {
                continue;
            }
            if used.is_required {
                let name = self.components.symbols.describe(used.name);
                let message = format!("The attribute '{name}' is required but missing.");
                self.report(node, None, Fault::new(code::ATTRIBUTE_MISSING, message));
            }
            let Some(given) = &used.attribute.constraint else {
                continue;
            };
            if let Ok(valid) = self.check(node, used.attribute.of_type, &given.text) {
                let name = self.components.symbols.describe(used.name);
                self.note_references(&valid, node, Some(&name));
            }
            if let (Some(values), Some(value)) = (&mut self.values, given.value.clone()) {
                values
                    .defaults
                    .entry(node)
                    .or_default()
                    .push((used.name, value));
            }
        }
    }
}

/// 3.3.4, "Element Locally Valid", 5.2.2: mixed content with a fixed value is only that text.
fn mixed_fault(frame: &Frame, fixed: &ValueConstraint) -> Option<Fault> {
    if frame.has_elements {
        let message = "The content must be the fixed value, without elements.";
        return Some(Fault::new(code::FIXED_WITH_ELEMENTS, message));
    }
    (frame.has_text && frame.text != fixed.text).then(|| {
        let message = format!(
            "The actual value '{}' does not match the fixed value constraint '{}'.",
            shown(&frame.text),
            shown(&fixed.text)
        );
        Fault::new(code::FIXED_TEXT, message)
    })
}

/// As libxml2 ends its messages about content
fn expectation(components: &Components, model: &Model, position: &Position) -> String {
    const MAX_NAMES: usize = 10;
    let mut names = model.expected(components, position);
    names.truncate(MAX_NAMES);
    match names.len() {
        0 => String::new(),
        1 => format!(" Expected is ( {} ).", names[0]),
        _ => format!(" Expected is one of ( {} ).", names.join(", ")),
    }
}
