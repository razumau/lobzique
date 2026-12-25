//! The doctype and its internal subset: entities, attribute defaults and types.
//! The external subset and external entities are never loaded.

use super::cursor::{is_space, Cursor, Read};
use super::error::{Code, Failure, Level};
use std::collections::HashMap;
use std::sync::Arc;

/// How deep entities can refer to other entities: libxml2's limit.
pub(super) const MAX_ENTITY_DEPTH: usize = 40;

/// Expansion past this many bytes can be at most `MAX_AMPLIFICATION` times
/// the input read so far: libxml2's limits.
const FREE_EXPANSION: usize = 1_000_000;
const MAX_AMPLIFICATION: usize = 5;
/// The cost of a reference by itself, so that empty entities cost something.
const REFERENCE_COST: usize = 20;

/// Errors that do not end the parse are kept up to this number, as libxml2 keeps
/// them. Fatal ones have a limit of their own, so that others can't crowd them out
/// and make the document look well-formed.
const MAX_NOTES: usize = 100;

#[derive(Clone)]
pub(super) enum Entity {
    Internal(Arc<String>),
    External,
    Unparsed,
}

struct DeclaredAttribute {
    name: String,
    is_cdata: bool,
    default: Option<String>,
}

#[derive(Default)]
struct DeclaredAttributes {
    list: Vec<DeclaredAttribute>,
    by_name: HashMap<String, usize>,
}

pub(super) struct Doctype<'a> {
    pub name: &'a str,
    pub public_id: Option<&'a str>,
    pub system_id: Option<&'a str>,
    pub internal_subset: Option<&'a str>,
}

#[derive(Default)]
pub(super) struct Dtd {
    entities: HashMap<Arc<str>, Entity>,
    parameter_entities: HashMap<Arc<str>, Entity>,
    attributes: HashMap<String, DeclaredAttributes>,
    pub has_doctype: bool,
    pub standalone: bool,
    /// There are declarations that this parser has not read, so an undeclared
    /// entity is no error.
    is_partial: bool,
    /// After an unread parameter entity, declarations are checked but not used
    /// (XML 1.0, 5.1).
    skips_declarations: bool,
    /// The length of the input that is no longer in the text being read.
    pub discarded: usize,
    /// The length of the input read so far.
    read: usize,
    pub expanded: usize,
    /// Goes on after fatal errors, where that is possible.
    pub recovers: bool,
    /// What went wrong without ending the parse.
    pub notes: Vec<(Level, Failure)>,
    noted: usize,
    noted_fatal: usize,
}

impl Dtd {
    /// Notes that the document was read up to this position of its text.
    pub fn read_to(&mut self, position: usize) {
        self.read = self.discarded + position;
    }

    /// `doctypedecl`, after its `<!DOCTYPE`.
    pub fn doctype<'a>(&mut self, cursor: &mut Cursor<'a>) -> Read<Doctype<'a>> {
        cursor.space()?;
        let name = cursor.name()?;
        let spaced = cursor.skip_space();
        let (mut public_id, mut system_id) = (None, None);
        if cursor.looking_at("SYSTEM") || cursor.looking_at("PUBLIC") {
            if !spaced {
                return cursor.fail(Code::SpaceRequired, "Expected white space");
            }
            let system;
            (public_id, system) = external_id(cursor)?;
            system_id = Some(system);
            self.is_partial = true;
            cursor.skip_space();
        }
        let mut internal_subset = None;
        if cursor.take("[") {
            let start = cursor.position;
            self.declarations(cursor, &mut Vec::new())?;
            internal_subset = Some(&cursor.text[start..cursor.position])
                .filter(|subset| !subset.bytes().all(is_space));
            cursor.expect("]", Code::InternalSubset)?;
            cursor.skip_space();
        }
        cursor.expect(">", Code::Doctype)?;
        Ok(Doctype {
            name,
            public_id,
            system_id,
            internal_subset,
        })
    }

    /// The declarations up to the `]` of the subset, or to the end of a parameter
    /// entity. `active` has the names of the parameter entities being read.
    fn declarations(&mut self, cursor: &mut Cursor<'_>, active: &mut Vec<Arc<str>>) -> Read<()> {
        loop {
            cursor.skip_space();
            if active.is_empty() {
                self.read_to(cursor.position);
                if cursor.peek() == Some(b']') {
                    return Ok(());
                }
            }
            if !active.is_empty() && cursor.is_at_end() {
                return Ok(());
            }
            if cursor.take("%") {
                self.parameter_reference(cursor, active)?;
            } else if cursor.take("<!--") {
                cursor.comment()?;
            } else if cursor.take("<?") {
                let target = cursor.target()?;
                cursor.instruction_data()?;
                self.check_no_colon(target, cursor);
            } else if cursor.take("<!ELEMENT") {
                element_declaration(cursor)?;
            } else if cursor.take("<!ATTLIST") {
                self.attribute_list(cursor)?;
            } else if cursor.take("<!ENTITY") {
                self.entity_declaration(cursor)?;
            } else if cursor.take("<!NOTATION") {
                self.notation_declaration(cursor)?;
            } else {
                return cursor.fail(Code::InternalSubset, "Expected a declaration or ']'");
            }
        }
    }

    fn parameter_reference(
        &mut self,
        cursor: &mut Cursor<'_>,
        active: &mut Vec<Arc<str>>,
    ) -> Read<()> {
        let name = cursor.name()?;
        cursor.expect(";", Code::InternalSubset)?;
        self.is_partial = true;
        match self.parameter_entities.get(name).cloned() {
            Some(Entity::Internal(text)) => {
                check_nesting(name, active.iter().map(|name| &**name), cursor.position)?;
                self.expand(text.len(), cursor.position)?;
                active.push(name.into());
                let noted = self.notes.len();
                let result = self.declarations(&mut Cursor::new(&text, 0), active);
                active.pop();
                // Positions in the entity mean nothing outside it.
                for (_, failure) in &mut self.notes[noted..] {
                    failure.position = cursor.position;
                }
                result
                    .map_err(|failure| Failure::new(failure.code, cursor.position, failure.message))
            }
            None if self.standalone => cursor.fail(
                Code::UndeclaredEntity,
                format!("Parameter entity '{name}' is not declared"),
            ),
            _ => {
                self.note_unloaded(name, cursor.position);
                self.skips_declarations = !self.standalone;
                Ok(())
            }
        }
    }

    /// `AttlistDecl`, after its `<!ATTLIST`.
    fn attribute_list(&mut self, cursor: &mut Cursor<'_>) -> Read<()> {
        cursor.space()?;
        let element = cursor.name()?;
        loop {
            let spaced = cursor.skip_space();
            if cursor.take(">") {
                return Ok(());
            }
            if !spaced {
                return cursor.fail(Code::SpaceRequired, "Expected white space");
            }
            let name = cursor.name()?;
            cursor.space()?;
            let is_cdata = attribute_type(cursor)?;
            cursor.space()?;
            let default = self.default_declaration(cursor, is_cdata)?;
            if self.skips_declarations {
                continue;
            }
            let declared = self.attributes.entry(element.to_owned()).or_default();
            if !declared.by_name.contains_key(name) {
                declared
                    .by_name
                    .insert(name.to_owned(), declared.list.len());
                declared.list.push(DeclaredAttribute {
                    name: name.to_owned(),
                    is_cdata,
                    default,
                });
            }
        }
    }

    fn default_declaration(
        &mut self,
        cursor: &mut Cursor<'_>,
        is_cdata: bool,
    ) -> Read<Option<String>> {
        if cursor.take("#REQUIRED") || cursor.take("#IMPLIED") {
            return Ok(None);
        }
        if cursor.take("#FIXED") {
            cursor.space()?;
        }
        let literal = cursor.quoted(Code::AttributeList)?;
        let value = self.attribute_value(literal, cursor.position)?;
        Ok(Some(if is_cdata {
            value
        } else {
            collapse_spaces(&value)
        }))
    }

    /// `EntityDecl`, after its `<!ENTITY`.
    fn entity_declaration(&mut self, cursor: &mut Cursor<'_>) -> Read<()> {
        cursor.space()?;
        let is_parameter = cursor.take("%");
        if is_parameter {
            cursor.space()?;
        }
        let name = cursor.name()?;
        self.check_no_colon(name, cursor);
        cursor.space()?;
        let entity = if cursor.looking_at("SYSTEM") || cursor.looking_at("PUBLIC") {
            external_id(cursor)?;
            let spaced = cursor.skip_space();
            if !is_parameter && cursor.looking_at("NDATA") {
                if !spaced {
                    return cursor.fail(Code::SpaceRequired, "Expected white space");
                }
                cursor.take("NDATA");
                cursor.space()?;
                cursor.name()?;
                Entity::Unparsed
            } else {
                Entity::External
            }
        } else {
            let literal = cursor.quoted(Code::EntityValue)?;
            let value = match entity_value(literal, cursor.position) {
                Ok(value) => value,
                Err(failure) => {
                    self.tolerate(failure)?;
                    String::new()
                }
            };
            Entity::Internal(value.into())
        };
        cursor.skip_space();
        cursor.expect(">", Code::EntityValue)?;
        if !self.skips_declarations {
            let entities = match is_parameter {
                true => &mut self.parameter_entities,
                false => &mut self.entities,
            };
            // The first declaration of an entity counts.
            entities.entry(name.into()).or_insert(entity);
        }
        Ok(())
    }

    /// `NotationDecl`, after its `<!NOTATION`.
    fn notation_declaration(&mut self, cursor: &mut Cursor<'_>) -> Read<()> {
        cursor.space()?;
        let name = cursor.name()?;
        self.check_no_colon(name, cursor);
        cursor.space()?;
        if cursor.take("PUBLIC") {
            cursor.space()?;
            public_id(cursor)?;
            if cursor.skip_space() && cursor.peek() != Some(b'>') {
                cursor.quoted(Code::Notation)?;
            }
        } else {
            external_id(cursor)?;
        }
        cursor.skip_space();
        cursor.expect(">", Code::Notation)
    }

    pub fn entity(&self, name: &str) -> Option<Entity> {
        self.entities.get(name).cloned()
    }

    /// An entity without a declaration ends the parse, unless there can be one
    /// that was not read (XML 1.0, 4.1, "Entity Declared").
    pub fn undeclared(&mut self, name: &str, position: usize) -> Read<()> {
        if self.standalone || !self.is_partial {
            let message = format!("Entity '{name}' is not declared");
            return self.tolerate(Failure::new(Code::UndeclaredEntity, position, message));
        }
        self.note_unloaded(name, position);
        Ok(())
    }

    pub fn note_unloaded(&mut self, name: &str, position: usize) {
        let message = format!("Entity '{name}' is not loaded");
        let failure = Failure::new(Code::UnloadedEntity, position, message);
        self.note(Level::Warning, failure);
    }

    pub fn note(&mut self, level: Level, failure: Failure) {
        if self.admits(level) {
            self.notes.push((level, failure));
        }
    }

    /// Counts an error, and says whether it is one of those that are kept.
    pub fn admits(&mut self, level: Level) -> bool {
        let count = match level {
            Level::Fatal => &mut self.noted_fatal,
            _ => &mut self.noted,
        };
        *count += 1;
        *count <= MAX_NOTES
    }

    pub fn has_fatal_notes(&self) -> bool {
        self.noted_fatal > 0
    }

    /// Notes a fatal error that the parse can go on after, if it recovers.
    pub fn tolerate(&mut self, failure: Failure) -> Read<()> {
        if !self.recovers {
            return Err(failure);
        }
        self.note(Level::Fatal, failure);
        Ok(())
    }

    pub fn check_no_colon(&mut self, name: &str, cursor: &Cursor<'_>) {
        if name.contains(':') {
            let message = format!("A colon is not allowed in '{name}'");
            let failure = Failure::new(Code::Colon, cursor.position, message);
            self.note(Level::Error, failure);
        }
    }

    /// Counts text that the input makes the parser repeat.
    pub fn expand(&mut self, length: usize, position: usize) -> Read<()> {
        self.expanded = self.expanded.saturating_add(length + REFERENCE_COST);
        let allowed = self.read.saturating_mul(MAX_AMPLIFICATION);
        if self.expanded > FREE_EXPANSION && self.expanded > allowed {
            let message = "Entities and attribute defaults expand to too much text";
            return Err(Failure::new(Code::ResourceLimit, position, message));
        }
        Ok(())
    }

    /// The value of an attribute from its literal (XML 1.0, 3.3.3), before
    /// the part that depends on its type.
    pub fn attribute_value(&mut self, literal: &str, position: usize) -> Read<String> {
        let mut value = String::with_capacity(literal.len());
        self.append_value(literal, position, &mut value, &mut Vec::new())?;
        Ok(value)
    }

    fn append_value(
        &mut self,
        text: &str,
        position: usize,
        value: &mut String,
        active: &mut Vec<Arc<str>>,
    ) -> Read<()> {
        let mut cursor = Cursor::new(text, 0);
        loop {
            let rest = cursor.rest();
            let special = |c| matches!(c, '<' | '&' | '\t' | '\n' | '\r');
            let plain = rest.find(special).unwrap_or(rest.len());
            value.push_str(&rest[..plain]);
            cursor.position += plain;
            match cursor.peek() {
                None => return Ok(()),
                Some(b'<') => {
                    let message = "'<' is not allowed in attribute values";
                    self.tolerate(Failure::new(Code::LessThanInAttribute, position, message))?;
                    value.push('<');
                    cursor.position += 1;
                }
                Some(b'&') => {
                    if let Err(failure) =
                        self.append_reference(&mut cursor, position, value, active)
                    {
                        // The end of the literal is not the end of the input.
                        let failure = Failure::new(failure.code, position, failure.message);
                        if matches!(failure.code, Code::ResourceLimit | Code::EntityLoop) {
                            return Err(failure);
                        }
                        // What was read of the reference is dropped.
                        self.tolerate(failure)?;
                    }
                }
                Some(_) => {
                    value.push(' ');
                    cursor.position += 1;
                }
            }
        }
    }

    fn append_reference(
        &mut self,
        cursor: &mut Cursor<'_>,
        position: usize,
        value: &mut String,
        active: &mut Vec<Arc<str>>,
    ) -> Read<()> {
        let start = cursor.position;
        if cursor.take("&#") {
            value.push(cursor.character_reference()?);
            return Ok(());
        }
        cursor.take("&");
        let name = cursor.name()?;
        cursor.expect(";", Code::UndeclaredEntity)?;
        if let Some(character) = predefined_entity(name) {
            value.push(character);
            return Ok(());
        }
        match self.entity(name) {
            Some(Entity::Internal(text)) => {
                check_nesting(name, active.iter().map(|name| &**name), position)?;
                self.expand(text.len(), position)?;
                active.push(name.into());
                self.append_value(&text, position, value, active)?;
                active.pop();
                Ok(())
            }
            Some(Entity::External | Entity::Unparsed) => cursor.fail(
                Code::ExternalEntityInAttribute,
                format!("Attribute values can't refer to the external entity '{name}'"),
            ),
            None => {
                self.undeclared(name, position)?;
                value.push_str(&cursor.text[start..cursor.position]);
                Ok(())
            }
        }
    }

    /// The value of a declared attribute by its type.
    pub fn typed_value(&self, element: &str, attribute: &str, value: String) -> String {
        let is_cdata = self.attributes.get(element).is_none_or(|declared| {
            declared
                .by_name
                .get(attribute)
                .is_none_or(|&index| declared.list[index].is_cdata)
        });
        if is_cdata {
            value
        } else {
            collapse_spaces(&value)
        }
    }

    /// The declared defaults for an element, in order.
    pub fn defaults(&self, element: &str) -> impl Iterator<Item = (&str, &str)> {
        self.attributes
            .get(element)
            .into_iter()
            .flat_map(|declared| &declared.list)
            .filter_map(|attribute| Some((&*attribute.name, attribute.default.as_deref()?)))
    }
}

pub(super) fn predefined_entity(name: &str) -> Option<char> {
    Some(match name {
        "lt" => '<',
        "gt" => '>',
        "amp" => '&',
        "quot" => '"',
        "apos" => '\'',
        _ => return None,
    })
}

/// Fails if the entity is inside itself or too deep in others.
pub(super) fn check_nesting<'a>(
    name: &str,
    active: impl ExactSizeIterator<Item = &'a str>,
    position: usize,
) -> Read<()> {
    if active.len() >= MAX_ENTITY_DEPTH {
        let message = "Entities are nested too deep";
        return Err(Failure::new(Code::ResourceLimit, position, message));
    }
    if active.into_iter().any(|active| active == name) {
        let message = format!("Entity '{name}' refers to itself");
        return Err(Failure::new(Code::EntityLoop, position, message));
    }
    Ok(())
}

fn collapse_spaces(value: &str) -> String {
    let words = value.split(' ').filter(|word| !word.is_empty());
    words.collect::<Vec<_>>().join(" ")
}

/// `EntityValue` without its quotes: the replacement text. Character references
/// are expanded, and references to general entities stay.
fn entity_value(literal: &str, position: usize) -> Read<String> {
    let mut value = String::with_capacity(literal.len());
    let mut cursor = Cursor::new(literal, 0);
    let failed = |failure: Failure| Failure::new(failure.code, position, failure.message);
    loop {
        let rest = cursor.rest();
        let plain = rest.find(['&', '%']).unwrap_or(rest.len());
        value.push_str(&rest[..plain]);
        cursor.position += plain;
        let start = cursor.position;
        if cursor.is_at_end() {
            return Ok(value);
        }
        if cursor.take("&#") {
            value.push(cursor.character_reference().map_err(failed)?);
        } else if cursor.take("&") {
            cursor.name().map_err(failed)?;
            cursor.expect(";", Code::EntityValue).map_err(failed)?;
            value.push_str(&literal[start..cursor.position]);
        } else {
            let message = "'%' is not allowed in entity values of the internal subset";
            return Err(Failure::new(Code::EntityValue, position, message));
        }
    }
}

/// `ExternalID`: the public and the system identifier.
fn external_id<'a>(cursor: &mut Cursor<'a>) -> Read<(Option<&'a str>, &'a str)> {
    let public_id = if cursor.take("PUBLIC") {
        cursor.space()?;
        Some(public_id(cursor)?)
    } else {
        cursor.expect("SYSTEM", Code::Literal)?;
        None
    };
    cursor.space()?;
    Ok((public_id, cursor.quoted(Code::Literal)?))
}

/// `PubidLiteral`
fn public_id<'a>(cursor: &mut Cursor<'a>) -> Read<&'a str> {
    let start = cursor.position;
    let public_id = cursor.quoted(Code::Literal)?;
    let allowed =
        |byte: u8| byte.is_ascii_alphanumeric() || b" \r\n-'()+,./:=?;!*#@$_%".contains(&byte);
    if public_id.bytes().all(allowed) {
        return Ok(public_id);
    }
    let message = "Invalid character in a public identifier";
    Err(Failure::new(Code::Literal, start, message))
}

/// `AttType`. Returns whether it is `CDATA`.
fn attribute_type(cursor: &mut Cursor<'_>) -> Read<bool> {
    if cursor.peek() == Some(b'(') {
        enumeration(cursor, Cursor::name_token)?;
        return Ok(false);
    }
    let start = cursor.position;
    match cursor.name()? {
        "CDATA" => Ok(true),
        "ID" | "IDREF" | "IDREFS" | "ENTITY" | "ENTITIES" | "NMTOKEN" | "NMTOKENS" => Ok(false),
        "NOTATION" => {
            cursor.space()?;
            enumeration(cursor, Cursor::name)?;
            Ok(false)
        }
        _ => Err(Failure {
            at_end: cursor.is_at_end(),
            ..Failure::new(Code::AttributeList, start, "Expected an attribute type")
        }),
    }
}

fn enumeration<'a>(
    cursor: &mut Cursor<'a>,
    item: impl Fn(&mut Cursor<'a>) -> Read<&'a str>,
) -> Read<()> {
    cursor.expect("(", Code::AttributeList)?;
    loop {
        cursor.skip_space();
        item(cursor)?;
        cursor.skip_space();
        if cursor.take(")") {
            return Ok(());
        }
        cursor.expect("|", Code::AttributeList)?;
    }
}

/// `elementdecl`, after its `<!ELEMENT`.
fn element_declaration(cursor: &mut Cursor<'_>) -> Read<()> {
    cursor.space()?;
    cursor.name()?;
    cursor.space()?;
    if !cursor.take("EMPTY") && !cursor.take("ANY") {
        cursor.expect("(", Code::ContentModel)?;
        cursor.skip_space();
        if cursor.take("#PCDATA") {
            mixed_content(cursor)?;
        } else {
            element_content(cursor)?;
        }
    }
    cursor.skip_space();
    cursor.expect(">", Code::GreaterThanRequired)
}

/// `Mixed`, after its `#PCDATA`.
fn mixed_content(cursor: &mut Cursor<'_>) -> Read<()> {
    let mut has_names = false;
    loop {
        cursor.skip_space();
        if cursor.take(")") {
            break;
        }
        cursor.expect("|", Code::ContentModel)?;
        cursor.skip_space();
        cursor.name()?;
        has_names = true;
    }
    if !cursor.take("*") && has_names {
        return cursor.fail(Code::ContentModel, "Expected '*'");
    }
    Ok(())
}

/// `children`, after its first `(`. Nesting uses no stack.
fn element_content(cursor: &mut Cursor<'_>) -> Read<()> {
    let occurrence = |cursor: &mut Cursor<'_>| {
        _ = cursor.take("?") || cursor.take("*") || cursor.take("+");
    };
    // The separator of each open group, once one was read.
    let mut groups: Vec<Option<&str>> = vec![None];
    loop {
        cursor.skip_space();
        if cursor.take("(") {
            groups.push(None);
            continue;
        }
        cursor.name()?;
        occurrence(cursor);
        loop {
            cursor.skip_space();
            if cursor.take(")") {
                occurrence(cursor);
                groups.pop();
                if groups.is_empty() {
                    return Ok(());
                }
                continue;
            }
            let group = groups.last_mut().expect("returned with the last group");
            let separator = if cursor.looking_at("|") { "|" } else { "," };
            cursor.expect(group.unwrap_or(separator), Code::ContentModel)?;
            *group = Some(separator);
            break;
        }
    }
}
