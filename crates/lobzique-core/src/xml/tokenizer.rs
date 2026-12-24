//! XML 1.0, fifth edition, and Namespaces in XML 1.0 as a pull parser: the input
//! as a sequence of [`Event`]s, checked for well-formedness. It keeps no tree.
//! Entities declared in the internal subset are expanded. The input can come in
//! pieces, and how it is cut changes no event except, for SAX, where text is
//! split.

use super::cursor::{split_qualified_name, Cursor, Read};
use super::dtd::{check_nesting, predefined_entity, Dtd, Entity, MAX_NOTES};
use super::error::{Code, Failure, Level, ParseError};
use super::input::Input;
use super::lookup::Lookup;
use crate::dom::{LocalName, Namespace, NamespaceDefinition, Prefix, QualName};
use html5ever::ns;
use memchr::{memchr2, memchr_iter, memrchr};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

const XMLNS_NAMESPACE: &str = "http://www.w3.org/2000/xmlns/";

/// How deep elements can nest, without and with the `HUGE` option: libxml2's
/// limits.
const MAX_DEPTH: usize = 256;
const MAX_DEPTH_HUGE: usize = 2048;

/// For SAX, text this long is not held back until its end: libxml2's
/// `XML_PARSER_BIG_BUFFER_SIZE`.
const LONG_TEXT: usize = 300;
/// The most text that references in it can add up to in one event for SAX.
const MAX_TEXT: usize = 1 << 16;

/// Up to this many attributes, comparing each two is faster than hashing.
const FEW_ATTRIBUTES: usize = 8;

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
    /// A reference to a general entity. Only for SAX, and after the events of its
    /// replacement text.
    Reference {
        name: String,
        /// `None` for one that is not loaded.
        content: Option<Arc<String>>,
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
    text: Arc<String>,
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
    is_for_sax: bool,
    max_depth: usize,
    sources: Vec<Source>,
    /// Some input came, so a byte order mark is no longer one.
    has_started: bool,
    /// All the input is there.
    is_complete: bool,
    needs_input: bool,
    /// The search for the end of the next markup, if it is not in the input
    /// yet.
    lookup: Option<Lookup>,
    /// Why the input stops where its text ends, if it was cut there.
    input_error: Option<(Code, String)>,
    dtd: Dtd,
    names: String,
    open: Vec<OpenElement>,
    scope: Scope,
    /// The last start tag was an empty element's.
    ends_element: bool,
    /// The length of the `>` or `/>` of the start tag that was the last event.
    tag_end: usize,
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
        let mut tokenizer = Tokenizer::in_pieces(huge);
        tokenizer.feed(input);
        tokenizer.finish();
        tokenizer
    }

    /// Reads a document that [`Tokenizer::feed`] gives.
    pub fn in_pieces(huge: bool) -> Tokenizer {
        Tokenizer::with_state(huge, State::Start)
    }

    /// Reads a document as [`Tokenizer::in_pieces`]. References to entities are
    /// events, and the ones that are not loaded are not in the text. Long text
    /// can be split.
    pub fn for_sax() -> Tokenizer {
        let mut tokenizer = Tokenizer::in_pieces(false);
        tokenizer.is_for_sax = true;
        tokenizer
    }

    /// Reads `content`, with these namespaces in scope.
    pub fn for_fragment(
        input: Input,
        huge: bool,
        namespaces: impl IntoIterator<Item = NamespaceDefinition>,
    ) -> Tokenizer {
        let mut tokenizer = Tokenizer::with_state(huge, State::Content);
        tokenizer.is_fragment = true;
        tokenizer.feed(input);
        tokenizer.finish();
        for definition in namespaces {
            tokenizer.scope.bind(&definition);
        }
        tokenizer
    }

    fn with_state(huge: bool, state: State) -> Tokenizer {
        Tokenizer {
            state,
            is_fragment: false,
            is_for_sax: false,
            max_depth: if huge { MAX_DEPTH_HUGE } else { MAX_DEPTH },
            sources: vec![Source {
                text: Arc::default(),
                position: 0,
                entity: None,
                depth: 0,
            }],
            has_started: false,
            is_complete: false,
            needs_input: false,
            lookup: None,
            input_error: None,
            dtd: Dtd::default(),
            names: String::new(),
            open: Vec::new(),
            scope: Scope::default(),
            ends_element: false,
            tag_end: 0,
            text: String::new(),
            has_references: false,
            failed: None,
            errors: VecDeque::new(),
            error_count: 0,
            location: Location::default(),
        }
    }

    pub fn set_huge(&mut self, huge: bool) {
        self.max_depth = if huge { MAX_DEPTH_HUGE } else { MAX_DEPTH };
    }

    /// Adds the next piece of the input. After an error in it nothing more
    /// is read.
    pub fn feed(&mut self, input: Input) {
        if self.is_complete {
            return;
        }
        self.tag_end = 0;
        let source = &mut self.sources[0];
        // Moving no more than what is dropped keeps the cost linear.
        if source.position >= source.text.len() - source.position {
            self.location.discard(&source.text, source.position);
            self.dtd.discarded += source.position;
            Arc::make_mut(&mut source.text).drain(..source.position);
            source.position = 0;
        }
        let Input { mut text, error } = input;
        if !self.has_started && !text.is_empty() {
            self.has_started = true;
            if text.starts_with('\u{FEFF}') && !self.is_fragment {
                text.remove(0);
            }
        }
        if source.text.is_empty() {
            source.text = Arc::new(text);
        } else {
            Arc::make_mut(&mut source.text).push_str(&text);
        }
        if error.is_some() {
            self.input_error = error;
            self.is_complete = true;
        }
    }

    /// There is no more input.
    pub fn finish(&mut self) {
        self.is_complete = true;
    }

    /// Whether the last event is missing because the rest of the input is.
    pub fn needs_input(&self) -> bool {
        self.needs_input
    }

    /// The line and column that were read up to. After a start tag they are of
    /// its `>` or `/>`, as in libxml2.
    pub fn position(&mut self) -> (u64, u64) {
        let source = &self.sources[0];
        self.location
            .at(&source.text, source.position - self.tag_end)
    }

    /// The next event. `None` at the end, after an error, and if it
    /// [needs input](Tokenizer::needs_input).
    pub fn next_event(&mut self) -> Result<Option<Event>, ParseError> {
        self.needs_input = false;
        self.tag_end = 0;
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
        self.dtd.read_to(self.sources[0].position);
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
        self.dtd.discarded + self.sources[0].position + self.dtd.expanded
    }

    /// Whether all of the markup at the position is there. If not, more input is
    /// needed.
    fn has_markup(&mut self) -> bool {
        // Entities are complete.
        if self.is_complete || self.sources.len() > 1 {
            return true;
        }
        let source = &self.sources[0];
        let markup = &source.text.as_bytes()[source.position..];
        if self.lookup.is_none() {
            self.lookup = Lookup::new(markup);
        }
        let has_end = self
            .lookup
            .as_mut()
            .is_some_and(|lookup| lookup.finds_end(markup));
        if has_end {
            self.lookup = None;
        }
        self.needs_input = !has_end;
        has_end
    }

    fn advance(&mut self) -> Read<Option<Event>> {
        match self.state {
            State::Start => {
                let source = &self.sources[0];
                if source.text.is_empty() && !self.is_complete {
                    self.needs_input = true;
                    return Ok(None);
                }
                if source.text.starts_with('<') && !self.has_markup() {
                    return Ok(None);
                }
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
        let text = Arc::clone(&self.sources[0].text);
        if !text.starts_with("<?xml") {
            return Ok(None);
        }
        // An open quote must not make what follows part of it.
        let end = text.find("?>").map(|start| start + "?>".len());
        let mut cursor = Cursor::new(&text[..end.unwrap_or(text.len())], 0);
        self.read_declaration(&mut cursor)
            .map_err(|failure| Failure {
                at_end: failure.at_end && end.is_none(),
                ..failure
            })
    }

    fn read_declaration(&mut self, cursor: &mut Cursor<'_>) -> Read<Option<Event>> {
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
        self.sources[0].position = cursor.position;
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
        if cursor.is_at_end()
            && self.is_complete
            && self.state == State::Epilog
            && self.input_error.is_none()
        {
            self.state = State::Done;
            return Ok(None);
        }
        if cursor.is_at_end() && !self.is_complete {
            self.needs_input = true;
            return Ok(None);
        }
        if cursor.peek() == Some(b'<') && !self.has_markup() {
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
        if text.is_empty() && self.dtd.discarded == 0 {
            return cursor.fail(Code::DocumentEmpty, "Document is empty");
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
            let source = self.sources.last().expect("the document stays open");
            let is_in_entity = source.entity.is_some();
            let text = Arc::clone(&source.text);
            let mut cursor = Cursor::new(&text, source.position);
            match cursor.peek() {
                None if is_in_entity => {
                    if self.open.len() != source.depth {
                        return Err(Failure::new(
                            Code::EntityBoundary,
                            cursor.position,
                            "An element that starts in an entity must end in it",
                        ));
                    }
                    if self.is_for_sax && !self.text.is_empty() {
                        return Ok(Some(self.take_text()));
                    }
                    let entity = self.sources.pop().and_then(|source| source.entity);
                    if let (true, Some(name)) = (self.is_for_sax, entity) {
                        return Ok(Some(Event::Reference {
                            name: name.to_string(),
                            content: Some(text),
                        }));
                    }
                }
                None if self.is_complete => return self.end_of_input(&cursor),
                None => return Ok(self.wait_for_text()),
                Some(b'<') if !self.text.is_empty() => return Ok(Some(self.take_text())),
                Some(b'<') if !self.has_markup() => return Ok(None),
                Some(b'<') => return self.markup(&mut cursor).map(Some),
                Some(b'&') if self.is_for_sax && self.text.len() >= MAX_TEXT => {
                    return Ok(Some(self.take_text()));
                }
                Some(b'&') if !self.has_markup() => return Ok(None),
                Some(b'&') => {
                    if let Some(event) = self.reference(&mut cursor)? {
                        return Ok(Some(event));
                    }
                }
                Some(_) => {
                    let rest = cursor.rest();
                    let mut run =
                        &rest[..memchr2(b'<', b'&', rest.as_bytes()).unwrap_or(rest.len())];
                    let end = memchr_iter(b']', run.as_bytes())
                        .find(|&end| run.as_bytes()[end..].starts_with(b"]]>"));
                    if let Some(end) = end {
                        self.text.push_str(&run[..end]);
                        let message = "']]>' is not allowed in text";
                        let position = cursor.position + end;
                        return Err(Failure::new(Code::CDataEndInText, position, message));
                    }
                    if run.len() == rest.len() && !is_in_entity && !self.is_complete {
                        // The rest of a "]]>" can follow.
                        run = ["]]", "]"]
                            .iter()
                            .find_map(|end| run.strip_suffix(end))
                            .unwrap_or(run);
                        if run.is_empty() {
                            return Ok(self.wait_for_text());
                        }
                    }
                    self.text.push_str(run);
                    self.set_position(cursor.position + run.len());
                }
            }
        }
    }

    /// More input is needed for the end of the text. For SAX, long text is an event
    /// already.
    fn wait_for_text(&mut self) -> Option<Event> {
        if self.is_for_sax && self.text.len() >= LONG_TEXT {
            return Some(self.take_text());
        }
        self.needs_input = true;
        None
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
        let is_in_entity = self.sources.len() > 1;
        (self.ends_element, self.tag_end) = loop {
            let spaced = cursor.skip_space();
            if cursor.take(">") {
                break (false, 1);
            }
            if cursor.take("/>") {
                break (true, 2);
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
            if !is_in_entity {
                self.dtd.read_to(cursor.position);
            }
            let value = self.dtd.attribute_value(literal, cursor.position)?;
            attributes.push((attribute, self.dtd.typed_value(name, attribute, value)));
        };
        if is_in_entity {
            self.tag_end = 0;
        }
        self.set_position(cursor.position);

        if let Some(duplicate) = find_duplicate(&attributes) {
            let message = format!("Attribute '{duplicate}' is given twice");
            let failure = Failure::new(Code::DuplicateAttribute, cursor.position, message);
            return Err(failure);
        }
        let mut defaults: Vec<(String, String)> = self
            .dtd
            .defaults(name)
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        if !defaults.is_empty() {
            let given: HashSet<&str> = attributes.iter().map(|(name, _)| *name).collect();
            defaults.retain(|(name, _)| !given.contains(&**name));
        }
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

    /// `Reference` in content. An entity becomes the source to read from. For
    /// SAX, the text before it is an event first.
    fn reference(&mut self, cursor: &mut Cursor<'_>) -> Read<Option<Event>> {
        let start = cursor.position;
        if cursor.take("&#") {
            self.has_references = true;
            self.text.push(cursor.character_reference()?);
            self.set_position(cursor.position);
            return Ok(None);
        }
        cursor.take("&");
        let name = cursor.name()?;
        cursor.expect(";", Code::UndeclaredEntity)?;
        let predefined = predefined_entity(name);
        if self.is_for_sax && predefined.is_none() && !self.text.is_empty() {
            return Ok(Some(self.take_text()));
        }
        self.has_references = true;
        self.set_position(cursor.position);
        if self.sources.len() == 1 {
            self.dtd.read_to(cursor.position);
        }
        if let Some(character) = predefined {
            self.text.push(character);
            return Ok(None);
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
                return Ok(None);
            }
            Some(Entity::Unparsed) => {
                let message = format!("Entity '{name}' is not text");
                return Err(Failure::new(Code::UnparsedEntity, start, message));
            }
            Some(Entity::External) => self.dtd.note_unloaded(name, start),
            None => self.dtd.undeclared(name, start)?,
        }
        self.collect_notes();
        if self.is_for_sax {
            return Ok(Some(Event::Reference {
                name: name.to_owned(),
                content: None,
            }));
        }
        self.text.push_str(&cursor.text[start..cursor.position]);
        Ok(None)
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

fn find_duplicate<'a>(attributes: &[(&'a str, String)]) -> Option<&'a str> {
    let mut names = attributes.iter().map(|(name, _)| *name);
    if attributes.len() > FEW_ATTRIBUTES {
        let mut seen = HashSet::with_capacity(attributes.len());
        return names.find(|name| !seen.insert(*name));
    }
    names
        .enumerate()
        .find(|(index, name)| {
            attributes[..*index]
                .iter()
                .any(|(before, _)| before == name)
        })
        .map(|(_, name)| name)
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
    /// The lines and columns before the text.
    discarded: (u64, u64),
}

impl Location {
    fn at(&mut self, text: &str, position: usize) -> (u64, u64) {
        if position < self.position {
            self.position = 0;
            (self.lines, self.columns) = self.discarded;
        }
        let mut passed = &text.as_bytes()[self.position..position];
        if let Some(last) = memrchr(b'\n', passed) {
            self.lines += passed.iter().filter(|&&byte| byte == b'\n').count() as u64;
            self.columns = 0;
            passed = &passed[last + 1..];
        }
        let is_character_start = |byte: &&u8| **byte & 0xC0 != 0x80;
        self.columns += passed.iter().filter(is_character_start).count() as u64;
        self.position = position;
        (self.lines + 1, self.columns + 1)
    }

    /// The text up to `length` is about to be dropped.
    fn discard(&mut self, text: &str, length: usize) {
        self.at(text, length);
        self.position = 0;
        self.discarded = (self.lines, self.columns);
    }
}
