//! XML 1.0, fifth edition, and Namespaces in XML 1.0 as a pull parser: the input
//! as a sequence of [`Event`]s, checked for well-formedness. It keeps no tree.
//! Entities declared in the internal subset are expanded.

use super::cursor::{split_qualified_name, Cursor, Read};
use super::dtd::{check_nesting, predefined_entity, Dtd, Entity, MAX_NOTES};
use super::error::{Code, Failure, Level, ParseError};
use super::input::Input;
use crate::dom::{LocalName, Namespace, NamespaceDefinition, Prefix, QualName};
use html5ever::ns;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

const XMLNS_NAMESPACE: &str = "http://www.w3.org/2000/xmlns/";

/// How deep elements can nest, without and with the `HUGE` option: libxml2's
/// limits.
const MAX_DEPTH: usize = 256;
const MAX_DEPTH_HUGE: usize = 2048;

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Always the first event, if the document has a declaration.
    Declaration {
        version: String,
        encoding: Option<String>,
        standalone: Option<bool>,
    },
    Doctype {
        name: String,
        public_id: Option<String>,
        system_id: Option<String>,
        internal_subset: Option<String>,
    },
    /// An empty element gets an `EndElement` too.
    StartElement {
        name: QualName,
        attributes: Vec<(QualName, String)>,
        namespaces: Vec<NamespaceDefinition>,
        /// Written as `<a/>`, not `<a></a>`.
        is_empty: bool,
    },
    EndElement,
    /// All the text up to the next markup.
    Text {
        text: String,
        /// Some of it was written as a reference.
        has_references: bool,
    },
    CData(String),
    Comment(String),
    ProcessingInstruction {
        target: String,
        data: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Start,
    Prolog,
    Content,
    Epilog,
    Done,
}

/// The document, or the replacement text of an entity being read.
struct Source {
    text: Arc<str>,
    position: usize,
    entity: Option<Arc<str>>,
    /// The number of open elements where the entity began. It must end with
    /// the same ones open.
    depth: usize,
}

struct OpenElement {
    /// Where its name starts in `Tokenizer::names`.
    name: usize,
    /// The length of `Scope::bound` before its definitions.
    bound: usize,
}

pub struct Tokenizer {
    state: State,
    is_fragment: bool,
    max_depth: usize,
    sources: Vec<Source>,
    /// Why the input stops where its text ends, if it was cut there.
    input_error: Option<(Code, String)>,
    dtd: Dtd,
    names: String,
    open: Vec<OpenElement>,
    scope: Scope,
    /// The last start tag was an empty element's.
    ends_element: bool,
    text: String,
    has_references: bool,
    /// The error that ended the parse, while the text before it is delivered.
    failed: Option<ParseError>,
    errors: VecDeque<ParseError>,
    error_count: usize,
    location: Location,
}

impl Tokenizer {
    pub fn new(input: Input, huge: bool) -> Tokenizer {
        Tokenizer::with_state(input.without_byte_order_mark(), huge, State::Start)
    }

    /// Reads `content`, with these namespaces in scope.
    pub fn for_fragment(
        input: Input,
        huge: bool,
        namespaces: impl IntoIterator<Item = NamespaceDefinition>,
    ) -> Tokenizer {
        let mut tokenizer = Tokenizer::with_state(input, huge, State::Content);
        tokenizer.is_fragment = true;
        for definition in namespaces {
            tokenizer.scope.bind(&definition);
        }
        tokenizer
    }

    fn with_state(input: Input, huge: bool, state: State) -> Tokenizer {
        let dtd = Dtd::new(input.text.len());
        Tokenizer {
            state,
            is_fragment: false,
            max_depth: if huge { MAX_DEPTH_HUGE } else { MAX_DEPTH },
            sources: vec![Source {
                text: input.text.into(),
                position: 0,
                entity: None,
                depth: 0,
            }],
            input_error: input.error,
            dtd,
            names: String::new(),
            open: Vec::new(),
            scope: Scope::default(),
            ends_element: false,
            text: String::new(),
            has_references: false,
            failed: None,
            errors: VecDeque::new(),
            error_count: 0,
            location: Location::default(),
        }
    }

    /// The next event. `None` at the end, and after an error.
    pub fn next_event(&mut self) -> Result<Option<Event>, ParseError> {
        if let Some(error) = self.failed.take() {
            self.state = State::Done;
            return Err(error);
        }
        if self.state == State::Done {
            return Ok(None);
        }
        if self.ends_element {
            self.ends_element = false;
            return Ok(Some(self.end_element()));
        }
        let event = self.advance();
        self.collect_notes();
        event.or_else(|failure| {
            let error = self.locate(Level::Fatal, failure);
            if self.text.is_empty() {
                self.state = State::Done;
                return Err(error);
            }
            self.failed = Some(error);
            Ok(Some(self.take_text()))
        })
    }

    /// Locates what went wrong, while the source it was found in is the current
    /// one.
    fn collect_notes(&mut self) {
        for (level, failure) in std::mem::take(&mut self.dtd.notes) {
            if self.error_count < MAX_NOTES {
                self.error_count += 1;
                let error = self.locate(level, failure);
                self.errors.push_back(error);
            }
        }
    }

    /// The oldest error that did not end the parse and was not taken yet.
    pub fn take_error(&mut self) -> Option<ParseError> {
        self.errors.pop_front()
    }

    /// The bytes read so far, expansions included.
    pub fn progress(&self) -> usize {
        self.sources[0].position + self.dtd.expanded
    }

    fn advance(&mut self) -> Read<Option<Event>> {
        match self.state {
            State::Start => {
                self.state = State::Prolog;
                match self.declaration()? {
                    Some(declaration) => Ok(Some(declaration)),
                    None => self.outside_root(),
                }
            }
            State::Prolog | State::Epilog => self.outside_root(),
            State::Content => self.content(),
            State::Done => Ok(None),
        }
    }

    /// `XMLDecl?`
    fn declaration(&mut self) -> Read<Option<Event>> {
        let source = &mut self.sources[0];
        let mut cursor = Cursor::new(&source.text, 0);
        let code = Code::XmlDeclaration;
        if !cursor.take("<?xml") || !cursor.skip_space() {
            return Ok(None);
        }
        cursor.expect("version", code)?;
        cursor.equals(code)?;
        let version = cursor.quoted(code)?;
        let minor = version.strip_prefix("1.").unwrap_or_default();
        if minor.is_empty() || !minor.bytes().all(|byte| byte.is_ascii_digit()) {
            return cursor.fail(
                Code::UnknownVersion,
                format!("Unsupported version '{version}'"),
            );
        }
        let mut spaced = cursor.skip_space();
        let mut encoding = None;
        if spaced && cursor.take("encoding") {
            cursor.equals(code)?;
            let name = cursor.quoted(code)?;
            let is_name = name.starts_with(|c: char| c.is_ascii_alphabetic())
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte));
            if !is_name {
                return cursor.fail(code, "Invalid encoding name");
            }
            encoding = Some(name.to_owned());
            spaced = cursor.skip_space();
        }
        let mut standalone = None;
        if spaced && cursor.take("standalone") {
            cursor.equals(code)?;
            standalone = match cursor.quoted(code)? {
                "yes" => Some(true),
                "no" => Some(false),
                _ => return cursor.fail(code, "standalone must be 'yes' or 'no'"),
            };
            cursor.skip_space();
        }
        cursor.expect("?>", code)?;
        self.dtd.standalone = standalone == Some(true);
        let event = Event::Declaration {
            version: version.to_owned(),
            encoding,
            standalone,
        };
        source.position = cursor.position;
        Ok(Some(event))
    }

    /// The prolog after its declaration, up to the root element, or what follows
    /// the root element.
    fn outside_root(&mut self) -> Read<Option<Event>> {
        let source = &mut self.sources[0];
        let text = Arc::clone(&source.text);
        let mut cursor = Cursor::new(&text, source.position);
        cursor.skip_space();
        source.position = cursor.position;
        if cursor.is_at_end() && self.state == State::Epilog && self.input_error.is_none() {
            self.state = State::Done;
            return Ok(None);
        }
        if let Some(event) = self.miscellaneous(&mut cursor)? {
            self.sources[0].position = cursor.position;
            return Ok(Some(event));
        }
        if self.state == State::Epilog {
            return cursor.fail(Code::DocumentEnd, "Extra content after the root element");
        }
        if cursor.take("<!DOCTYPE") {
            if self.dtd.has_doctype {
                return cursor.fail(Code::Doctype, "A document has one doctype");
            }
            self.dtd.has_doctype = true;
            let doctype = self.dtd.doctype(&mut cursor)?;
            let event = Event::Doctype {
                name: doctype.name.to_owned(),
                public_id: doctype.public_id.map(str::to_owned),
                system_id: doctype.system_id.map(str::to_owned),
                internal_subset: doctype.internal_subset.map(str::to_owned),
            };
            self.sources[0].position = cursor.position;
            return Ok(Some(event));
        }
        if cursor.peek() != Some(b'<') {
            return cursor.fail(Code::DocumentEmpty, "Expected the root element");
        }
        self.state = State::Content;
        self.start_tag().map(Some)
    }

    /// A comment or processing instruction, if one is next.
    fn miscellaneous(&mut self, cursor: &mut Cursor<'_>) -> Read<Option<Event>> {
        if cursor.take("<!--") {
            return Ok(Some(Event::Comment(cursor.comment()?.to_owned())));
        }
        if !cursor.take("<?") {
            return Ok(None);
        }
        let (target, data) = cursor.processing_instruction()?;
        self.dtd.check_no_colon(target, cursor);
        Ok(Some(Event::ProcessingInstruction {
            target: target.to_owned(),
            data: data.to_owned(),
        }))
    }

    fn content(&mut self) -> Read<Option<Event>> {
        loop {
            let source = self.sources.last_mut().expect("the document stays open");
            let text = Arc::clone(&source.text);
            let mut cursor = Cursor::new(&text, source.position);
            match cursor.peek() {
                None if source.entity.is_some() => {
                    if self.open.len() != source.depth {
                        return Err(Failure::new(
                            Code::EntityBoundary,
                            cursor.position,
                            "An element that starts in an entity must end in it",
                        ));
                    }
                    self.sources.pop();
                }
                None => return self.end_of_input(&cursor),
                Some(b'<') if !self.text.is_empty() => return Ok(Some(self.take_text())),
                Some(b'<') => return self.markup(&mut cursor).map(Some),
                Some(b'&') => self.reference(&mut cursor)?,
                Some(_) => {
                    let rest = cursor.rest();
                    let run = &rest[..rest.find(['<', '&']).unwrap_or(rest.len())];
                    if let Some(end) = run.find("]]>") {
                        self.text.push_str(&run[..end]);
                        let message = "']]>' is not allowed in text";
                        let position = cursor.position + end;
                        return Err(Failure::new(Code::CDataEndInText, position, message));
                    }
                    self.text.push_str(run);
                    source.position += run.len();
                }
            }
        }
    }

    fn end_of_input(&mut self, cursor: &Cursor<'_>) -> Read<Option<Event>> {
        if let Some(open) = self.open.last() {
            let name = &self.names[open.name..];
            return cursor.fail(Code::TagNotFinished, format!("Element '{name}' has no end"));
        }
        if self.input_error.is_some() {
            return cursor.fail(Code::DocumentEnd, "The input ends here");
        }
        if !self.text.is_empty() {
            return Ok(Some(self.take_text()));
        }
        self.state = State::Done;
        Ok(None)
    }

    fn markup(&mut self, cursor: &mut Cursor<'_>) -> Read<Event> {
        let event = if cursor.take("</") {
            self.end_tag(cursor)?
        } else if cursor.take("<![CDATA[") {
            Event::CData(cursor.until("]]>", Code::CData)?.to_owned())
        } else if let Some(event) = self.miscellaneous(cursor)? {
            event
        } else {
            return self.start_tag();
        };
        self.set_position(cursor.position);
        Ok(event)
    }

    fn set_position(&mut self, position: usize) {
        let source = self.sources.last_mut().expect("the document stays open");
        source.position = position;
    }

    fn end_tag(&mut self, cursor: &mut Cursor<'_>) -> Read<Event> {
        let start = cursor.position;
        let name = cursor.name()?;
        let depth = self.sources.last().map_or(0, |source| source.depth);
        if self.open.len() == depth {
            let message = format!("End tag '{name}' has no start tag");
            return Err(Failure::new(Code::TagMismatch, start, message));
        }
        let expected = &self.names[self.open.last().map_or(0, |open| open.name)..];
        if name != expected {
            let message = format!("Expected end tag '{expected}', got '{name}'");
            return Err(Failure {
                at_end: cursor.is_at_end(),
                ..Failure::new(Code::TagMismatch, start, message)
            });
        }
        cursor.skip_space();
        cursor.expect(">", Code::GreaterThanRequired)?;
        Ok(self.end_element())
    }

    fn end_element(&mut self) -> Event {
        let open = self.open.pop().expect("an element is open");
        self.names.truncate(open.name);
        self.scope.unbind(open.bound);
        if self.open.is_empty() && !self.is_fragment {
            self.state = State::Epilog;
        }
        Event::EndElement
    }

    fn start_tag(&mut self) -> Read<Event> {
        let source = self.sources.last().expect("the document stays open");
        let text = Arc::clone(&source.text);
        let mut cursor = Cursor::new(&text, source.position);
        cursor.expect("<", Code::NameRequired)?;
        let name = cursor.name()?;
        if self.open.len() > self.max_depth {
            let message = "Elements are nested too deep";
            return Err(Failure::new(Code::ResourceLimit, cursor.position, message));
        }
        let mut attributes = Vec::new();
        self.ends_element = loop {
            let spaced = cursor.skip_space();
            if cursor.take(">") {
                break false;
            }
            if cursor.take("/>") {
                break true;
            }
            if cursor.is_at_end() {
                return cursor.fail(Code::GreaterThanRequired, "Expected '>'");
            }
            if !spaced {
                return cursor.fail(Code::SpaceRequired, "Expected white space or '>'");
            }
            let attribute = cursor.name()?;
            cursor.equals(Code::AttributeWithoutValue)?;
            let literal = cursor.quoted(Code::AttributeWithoutValue)?;
            let value = self.dtd.attribute_value(literal, cursor.position)?;
            attributes.push((attribute, self.dtd.typed_value(name, attribute, value)));
        };
        self.set_position(cursor.position);

        let mut seen = HashSet::with_capacity(attributes.len());
        if let Some((duplicate, _)) = attributes.iter().find(|(name, _)| !seen.insert(*name)) {
            let message = format!("Attribute '{duplicate}' is given twice");
            let failure = Failure::new(Code::DuplicateAttribute, cursor.position, message);
            return Err(failure);
        }
        let defaults: Vec<(String, String)> = self
            .dtd
            .defaults(name)
            .filter(|(name, _)| !seen.contains(name))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        for (_, value) in &defaults {
            self.dtd.expand(value.len(), cursor.position)?;
        }
        let attributes = attributes
            .into_iter()
            .chain(
                defaults
                    .iter()
                    .map(|(name, value)| (&**name, value.clone())),
            )
            .collect();
        Ok(self.start_element(name, attributes, cursor.position))
    }

    /// Resolves the names of a start tag.
    fn start_element(
        &mut self,
        name: &str,
        attributes: Vec<(&str, String)>,
        position: usize,
    ) -> Event {
        self.open.push(OpenElement {
            name: self.names.len(),
            bound: self.scope.bound.len(),
        });
        self.names.push_str(name);

        let mut namespaces = Vec::new();
        for (attribute, href) in &attributes {
            let prefix = match attribute.strip_prefix("xmlns") {
                Some("") => None,
                Some(prefix) if prefix.starts_with(':') => Some(&prefix[1..]),
                _ => continue,
            };
            match check_definition(prefix, href) {
                Ok(true) => {
                    let definition = NamespaceDefinition {
                        prefix: prefix.map(Prefix::from),
                        href: Namespace::from(&**href),
                    };
                    self.scope.bind(&definition);
                    namespaces.push(definition);
                }
                Ok(false) => {}
                Err((code, message)) => self.namespace_error(code, position, message),
            }
        }

        let name = self.resolve(name, true, position);
        let mut expanded = HashSet::new();
        let mut resolved = Vec::with_capacity(attributes.len() - namespaces.len());
        for (attribute, value) in attributes {
            if attribute == "xmlns" || attribute.starts_with("xmlns:") {
                continue;
            }
            let attribute = self.resolve(attribute, false, position);
            if attribute.prefix.is_some()
                && !expanded.insert((attribute.ns.clone(), attribute.local.clone()))
            {
                let message = format!(
                    "Attribute '{}' in namespace '{}' is given twice",
                    attribute.local, attribute.ns
                );
                self.namespace_error(Code::DuplicateExpandedName, position, message);
            }
            resolved.push((attribute, value));
        }
        Event::StartElement {
            name,
            attributes: resolved,
            namespaces,
            is_empty: self.ends_element,
        }
    }

    /// A name with its namespace. One that can't be resolved is a local name
    /// as written, as in libxml2.
    fn resolve(&mut self, name: &str, is_element: bool, position: usize) -> QualName {
        let unresolved = QualName::new(None, ns!(), LocalName::from(name));
        match split_qualified_name(name) {
            Ok((None, _)) if is_element => QualName {
                ns: self.scope.namespace(None).unwrap_or(ns!()),
                ..unresolved
            },
            Ok((None, _)) => unresolved,
            Ok((Some(prefix), local)) => match self.scope.namespace(Some(prefix)) {
                Some(namespace) => QualName::new(
                    Some(Prefix::from(prefix)),
                    namespace,
                    LocalName::from(local),
                ),
                None => {
                    let message = format!("Namespace prefix '{prefix}' of '{name}' is not defined");
                    self.namespace_error(Code::UndefinedNamespace, position, message);
                    unresolved
                }
            },
            Err(()) => {
                let message = format!("'{name}' is not a qualified name");
                self.namespace_error(Code::QualifiedName, position, message);
                unresolved
            }
        }
    }

    fn namespace_error(&mut self, code: Code, position: usize, message: String) {
        self.dtd
            .note(Level::Error, Failure::new(code, position, message));
    }

    /// `Reference` in content. An entity becomes the source to read from.
    fn reference(&mut self, cursor: &mut Cursor<'_>) -> Read<()> {
        let start = cursor.position;
        self.has_references = true;
        if cursor.take("&#") {
            self.text.push(cursor.character_reference()?);
            self.set_position(cursor.position);
            return Ok(());
        }
        cursor.take("&");
        let name = cursor.name()?;
        cursor.expect(";", Code::UndeclaredEntity)?;
        self.set_position(cursor.position);
        if let Some(character) = predefined_entity(name) {
            self.text.push(character);
            return Ok(());
        }
        let entity = self.dtd.entity(name);
        match entity {
            Some(Entity::Internal(text)) => {
                let active = self.sources[1..]
                    .iter()
                    .map(|source| source.entity.as_deref().unwrap_or_default());
                check_nesting(name, active, start)?;
                self.dtd.expand(text.len(), start)?;
                self.sources.push(Source {
                    text,
                    position: 0,
                    entity: Some(name.into()),
                    depth: self.open.len(),
                });
                return Ok(());
            }
            Some(Entity::Unparsed) => {
                let message = format!("Entity '{name}' is not text");
                return Err(Failure::new(Code::UnparsedEntity, start, message));
            }
            Some(Entity::External) => self.dtd.note_unloaded(name, start),
            None => self.dtd.undeclared(name, start)?,
        }
        self.collect_notes();
        self.text.push_str(&cursor.text[start..cursor.position]);
        Ok(())
    }

    fn take_text(&mut self) -> Event {
        Event::Text {
            text: std::mem::take(&mut self.text),
            has_references: std::mem::take(&mut self.has_references),
        }
    }

    /// Finds the line and column. In an entity they are those after the reference
    /// to it in the document.
    fn locate(&mut self, level: Level, mut failure: Failure) -> ParseError {
        if self.sources.len() > 1 {
            failure.position = self.sources[0].position;
        } else if failure.at_end && level == Level::Fatal {
            if let Some((code, message)) = self.input_error.take() {
                (failure.code, failure.message) = (code, message);
                failure.position = self.sources[0].text.len();
            }
        }
        let (line, column) = self.location.at(&self.sources[0].text, failure.position);
        ParseError {
            code: failure.code,
            level,
            message: failure.message,
            line,
            column,
        }
    }
}

/// The namespace constraints on a definition. `false` for the one that can only
/// repeat what is built in.
fn check_definition(prefix: Option<&str>, href: &str) -> Result<bool, (Code, String)> {
    let reserved = |message: &str| Err((Code::ReservedNamespace, message.to_owned()));
    match prefix {
        Some("xml") if href == &*ns!(xml) => Ok(false),
        Some("xml") => reserved("The prefix 'xml' can't be bound to another namespace"),
        Some("xmlns") => reserved("The prefix 'xmlns' can't be defined"),
        _ if href == &*ns!(xml) => reserved("The XML namespace can't have another prefix"),
        _ if href == XMLNS_NAMESPACE => reserved("The xmlns namespace can't be bound"),
        Some(prefix) if !matches!(split_qualified_name(prefix), Ok((None, name)) if !name.is_empty()) =>
        {
            let message = format!("'xmlns:{prefix}' is not a qualified name");
            Err((Code::QualifiedName, message))
        }
        Some(prefix) if href.is_empty() => {
            let message = format!("Namespace prefix '{prefix}' can't be undefined");
            Err((Code::ReservedNamespace, message))
        }
        _ => Ok(true),
    }
}

/// The namespaces in scope. A lookup does not depend on how many there are.
#[derive(Default)]
struct Scope {
    /// Innermost last. The default namespace has an empty prefix.
    namespaces: HashMap<Box<str>, Vec<Namespace>>,
    /// The prefixes in the order they were bound.
    bound: Vec<Box<str>>,
}

impl Scope {
    fn bind(&mut self, definition: &NamespaceDefinition) {
        let prefix: Box<str> = definition.prefix.as_deref().unwrap_or_default().into();
        let namespaces = self.namespaces.entry(prefix.clone()).or_default();
        namespaces.push(definition.href.clone());
        self.bound.push(prefix);
    }

    fn unbind(&mut self, length: usize) {
        for prefix in self.bound.drain(length..) {
            if let Some(namespaces) = self.namespaces.get_mut(&prefix) {
                namespaces.pop();
            }
        }
    }

    fn namespace(&self, prefix: Option<&str>) -> Option<Namespace> {
        if prefix == Some("xml") {
            return Some(ns!(xml));
        }
        let namespaces = self.namespaces.get(prefix.unwrap_or_default())?;
        namespaces.last().cloned()
    }
}

/// The last position whose line and column were asked for, to count on from.
#[derive(Default)]
struct Location {
    position: usize,
    lines: u64,
    columns: u64,
}

impl Location {
    fn at(&mut self, text: &str, position: usize) -> (u64, u64) {
        if position < self.position {
            *self = Location::default();
        }
        for character in text[self.position..position].chars() {
            if character == '\n' {
                self.lines += 1;
                self.columns = 0;
            } else {
                self.columns += 1;
            }
        }
        self.position = position;
        (self.lines + 1, self.columns + 1)
    }
}
