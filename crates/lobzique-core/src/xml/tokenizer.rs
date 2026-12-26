//! XML 1.0, fifth edition, and Namespaces in XML 1.0 as a pull parser: the input
//! as a sequence of [`Event`]s, checked for well-formedness. It keeps no tree.
//! Entities declared in the internal subset are expanded. The input can come in
//! pieces, and how it is cut changes no event except, for SAX, where text is
//! split.

use super::cursor::{is_name_start, split_qualified_name, Cursor, Read};
use super::dtd::{check_nesting, predefined_entity, Dtd, Entity};
use super::error::{Code, Failure, Level, ParseError};
use super::input::{Input, InputError};
use super::lookup::Lookup;
use crate::dom::{LocalName, Namespace, NamespaceDefinition, Prefix, QualName};
use html5ever::ns;
use memchr::{memchr, memchr2, memchr_iter, memrchr};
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
    /// A reference to a general entity that is not loaded. For SAX also to one
    /// that is, after the events of its replacement text.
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
    input_error: Option<InputError>,
    /// What was corrected in the input that is not read yet
    repairs: VecDeque<(usize, InputError)>,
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
    location: Location,
    lines: LineCount,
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
    /// events. Long text can be split.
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
            repairs: VecDeque::new(),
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
            location: Location::default(),
            lines: LineCount::default(),
        }
    }

    pub fn set_huge(&mut self, huge: bool) {
        self.max_depth = if huge { MAX_DEPTH_HUGE } else { MAX_DEPTH };
    }

    /// Goes on after the fatal errors that are listed in docs/xml.md, with what
    /// libxml2 makes of them. Only for input that is whole.
    pub fn set_recover(&mut self, recover: bool) {
        self.dtd.recovers = recover;
    }

    /// Adds the next piece of the input. After an error in it nothing more
    /// is read.
    pub fn feed(&mut self, input: Input) {
        if self.is_complete {
            return;
        }
        self.tag_end = 0;
        crate::work::add(input.text.len());
        let source = &mut self.sources[0];
        // Moving no more than what is dropped keeps the cost linear.
        if source.position >= source.text.len() - source.position {
            self.location.discard(&source.text, source.position);
            self.dtd.discarded += source.position;
            crate::work::add(source.text.len());
            Arc::make_mut(&mut source.text).drain(..source.position);
            source.position = 0;
        }
        let Input {
            mut text,
            error,
            mut repairs,
        } = input;
        if !self.has_started && !text.is_empty() {
            self.has_started = true;
            if text.starts_with('\u{FEFF}') && !self.is_fragment {
                let mark = text.remove(0).len_utf8();
                for (position, _) in &mut repairs {
                    *position = position.saturating_sub(mark);
                }
            }
        }
        self.repairs.extend(repairs);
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

    /// The line that was read up to. In an entity it is that of the reference to it.
    /// Only for input that is whole.
    pub fn line(&mut self) -> u32 {
        let source = &self.sources[0];
        self.lines.at(&source.text, source.position)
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
        let read = self.sources[0].position;
        while self.repairs.front().is_some_and(|repair| repair.0 <= read) {
            let Some((position, (code, message))) = self.repairs.pop_front() else {
                break;
            };
            if self.dtd.admits(Level::Fatal) {
                let error = self.error_at(position, code, Level::Fatal, message);
                self.errors.push_back(error);
            }
        }
        for (level, failure) in std::mem::take(&mut self.dtd.notes) {
            let error = self.locate(level, failure);
            self.errors.push_back(error);
        }
    }

    /// Notes a fatal error that the parse can go on after, if it recovers.
    fn tolerate(&mut self, failure: Failure) -> Read<()> {
        self.dtd.tolerate(failure)?;
        self.collect_notes();
        Ok(())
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
                // Other markup is looked for when it is read, and only once.
                let declaration = "<?xml";
                let can_be_declared =
                    source.text.starts_with(declaration) || declaration.starts_with(&**source.text);
                if can_be_declared && !source.text.is_empty() && !self.has_markup() {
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
        if !cursor.take("<?xml") || !cursor.skip_space() {
            return Ok(None);
        }
        let mut declaration = Declaration::default();
        if let Err(failure) = self.read_declaration(&mut cursor, &mut declaration) {
            // An open quote can have read past the end.
            let failed_at = cursor.position.min(end.unwrap_or(text.len()) - 1);
            let Some(length) = memchr(b'>', &text.as_bytes()[failed_at..]) else {
                return Err(failure);
            };
            self.tolerate(Failure {
                at_end: failure.at_end && end.is_none(),
                ..failure
            })?;
            cursor = Cursor::new(&text, failed_at + length + 1);
        }
        self.dtd.standalone = declaration.standalone == Some(true);
        self.sources[0].position = cursor.position;
        Ok(Some(Event::Declaration {
            version: declaration.version.unwrap_or("1.0").to_owned(),
            encoding: declaration.encoding.map(str::to_owned),
            standalone: declaration.standalone,
        }))
    }

    /// `XMLDecl` from its version on. After an error `declaration` has what comes
    /// before it.
    fn read_declaration<'a>(
        &mut self,
        cursor: &mut Cursor<'a>,
        declaration: &mut Declaration<'a>,
    ) -> Read<()> {
        let code = Code::XmlDeclaration;
        let mut spaced = true;
        match read_version(cursor, &mut declaration.version) {
            Ok(()) => spaced = cursor.skip_space(),
            Err(failure) => {
                self.tolerate(failure)?;
                cursor.skip_space();
            }
        }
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
            declaration.encoding = Some(name);
            spaced = cursor.skip_space();
        }
        if spaced && cursor.take("standalone") {
            cursor.equals(code)?;
            declaration.standalone = match cursor.quoted(code)? {
                "yes" => Some(true),
                "no" => Some(false),
                _ => return cursor.fail(code, "standalone must be 'yes' or 'no'"),
            };
            cursor.skip_space();
        }
        cursor.expect("?>", code)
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
            let start = cursor.position;
            let comment = match cursor.comment() {
                Ok(comment) => comment,
                Err(failure) if cursor.text[start..].contains("-->") => {
                    crate::work::add(cursor.text[start..].find("-->").unwrap_or_default());
                    self.tolerate(failure)?;
                    cursor.position = start;
                    cursor.until("-->", Code::Comment)?
                }
                Err(failure) => return Err(failure),
            };
            return Ok(Some(Event::Comment(comment.to_owned())));
        }
        if !cursor.take("<?") {
            return Ok(None);
        }
        let start = cursor.position;
        let target = match cursor.target() {
            Err(failure) if failure.code == Code::ReservedTarget => {
                self.tolerate(failure)?;
                cursor.position = start;
                cursor.name()?
            }
            target => target?,
        };
        let data = cursor.instruction_data()?;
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
                    let is_balanced = self.open.len() == source.depth;
                    if !is_balanced {
                        self.tolerate(Failure::new(
                            Code::EntityBoundary,
                            cursor.position,
                            "An element that starts in an entity must end in it",
                        ))?;
                        return Ok(Some(match self.text.is_empty() {
                            true => self.end_element(),
                            false => self.take_text(),
                        }));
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
                Some(b'<') if self.dtd.recovers && !starts_markup(cursor.rest()) => {
                    _ = cursor.take("<?") || cursor.take("<");
                    let message = "'<' starts no markup";
                    self.tolerate(Failure::new(Code::NameRequired, cursor.position, message))?;
                    self.set_position(cursor.position);
                }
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
                    crate::work::add(run.len());
                    let mut start = cursor.position;
                    // Here and not in the next turn, which would look for its end again
                    while let Some(end) = memchr_iter(b']', run.as_bytes())
                        .find(|&end| run.as_bytes()[end..].starts_with(b"]]>"))
                    {
                        self.text.push_str(&run[..end]);
                        let message = "']]>' is not allowed in text";
                        let failure = Failure::new(Code::CDataEndInText, start + end, message);
                        self.tolerate(failure)?;
                        self.text.push_str("]]>");
                        run = &run[end + "]]>".len()..];
                        start += end + "]]>".len();
                        self.set_position(start);
                    }
                    let is_at_end = start + run.len() == text.len();
                    if is_at_end && !is_in_entity && !self.is_complete {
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
                    self.set_position(start + run.len());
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
            // The first error can be why they are open, so libxml2 reports no other.
            if self.dtd.has_fatal_notes() && self.input_error.is_none() {
                if !self.text.is_empty() {
                    return Ok(Some(self.take_text()));
                }
                self.state = State::Done;
                return Ok(None);
            }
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
        let name = match cursor.name() {
            Ok(name) => name,
            Err(failure) => {
                self.tolerate(failure)?;
                ""
            }
        };
        let depth = self.sources.last().map_or(0, |source| source.depth);
        if self.open.len() == depth {
            let message = format!("End tag '{name}' has no start tag");
            return Err(Failure::new(Code::TagMismatch, start, message));
        }
        let expected = &self.names[self.open.last().map_or(0, |open| open.name)..];
        if name != expected {
            let message = format!("Expected end tag '{expected}', got '{name}'");
            // The innermost element ends, whatever the name.
            self.tolerate(Failure {
                at_end: cursor.is_at_end(),
                ..Failure::new(Code::TagMismatch, start, message)
            })?;
        }
        cursor.skip_space();
        if let Err(failure) = cursor.expect(">", Code::GreaterThanRequired) {
            self.tolerate(failure)?;
        }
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
        // After an error the element is empty, and the rest of its tag is text.
        const BROKEN: (bool, usize) = (true, 0);
        (self.ends_element, self.tag_end) = loop {
            let spaced = cursor.skip_space();
            if cursor.take(">") {
                break (false, 1);
            }
            if cursor.take("/>") {
                break (true, 2);
            }
            if cursor.is_at_end() {
                let failure = cursor.failure(Code::GreaterThanRequired, "Expected '>'");
                self.tolerate(failure)?;
                break BROKEN;
            }
            if !spaced {
                let message = "Expected white space or '>'";
                self.tolerate(cursor.failure(Code::SpaceRequired, message))?;
                break BROKEN;
            }
            let attribute = match cursor.name() {
                Ok(name) => name,
                Err(failure) => {
                    self.tolerate(failure)?;
                    break BROKEN;
                }
            };
            let code = Code::AttributeWithoutValue;
            let literal = match cursor.equals(code).and_then(|()| cursor.quoted(code)) {
                Ok(literal) => literal,
                Err(failure) => {
                    self.tolerate(failure)?;
                    continue;
                }
            };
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
            self.tolerate(failure)?;
            let mut seen = HashSet::new();
            attributes.retain(|(name, _)| seen.insert(*name));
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

    /// `Reference` in content. An entity becomes the source to read from. If the
    /// reference is an event, the text before it is one first.
    fn reference(&mut self, cursor: &mut Cursor<'_>) -> Read<Option<Event>> {
        let start = cursor.position;
        if cursor.take("&#") {
            self.has_references = true;
            match cursor.character_reference() {
                Ok(character) => self.text.push(character),
                Err(failure) => self.tolerate(failure)?,
            }
            self.set_position(cursor.position);
            return Ok(None);
        }
        cursor.take("&");
        let name = cursor.name().and_then(|name| {
            cursor.expect(";", Code::UndeclaredEntity)?;
            Ok(name)
        });
        let name = match name {
            Ok(name) => name,
            Err(failure) => {
                self.tolerate(failure)?;
                self.set_position(cursor.position);
                return Ok(None);
            }
        };
        let predefined = predefined_entity(name);
        let entity = self.dtd.entity(name);
        let is_event = predefined.is_none()
            && (self.is_for_sax || !matches!(entity, Some(Entity::Internal(_))));
        if is_event && !self.text.is_empty() {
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
                self.tolerate(Failure::new(Code::UnparsedEntity, start, message))?;
            }
            Some(Entity::External) => self.dtd.note_unloaded(name, start),
            None => self.dtd.undeclared(name, start)?,
        }
        self.collect_notes();
        Ok(Some(Event::Reference {
            name: name.to_owned(),
            content: None,
        }))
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
        self.error_at(failure.position, failure.code, level, failure.message)
    }

    fn error_at(
        &mut self,
        position: usize,
        code: Code,
        level: Level,
        message: String,
    ) -> ParseError {
        let (line, column) = self.location.at(&self.sources[0].text, position);
        ParseError {
            code,
            level,
            message,
            line,
            column,
        }
    }
}

#[derive(Default)]
struct Declaration<'a> {
    version: Option<&'a str>,
    encoding: Option<&'a str>,
    standalone: Option<bool>,
}

/// `VersionInfo`, after its white space.
fn read_version<'a>(cursor: &mut Cursor<'a>, version: &mut Option<&'a str>) -> Read<()> {
    let code = Code::XmlDeclaration;
    cursor.expect("version", code)?;
    cursor.equals(code)?;
    let given = cursor.quoted(code)?;
    *version = Some(given);
    let minor = given.strip_prefix("1.").unwrap_or_default();
    if minor.is_empty() || !minor.bytes().all(|byte| byte.is_ascii_digit()) {
        let message = format!("Unsupported version '{given}'");
        return cursor.fail(Code::UnknownVersion, message);
    }
    Ok(())
}

/// Whether what starts with a `<` can be markup. libxml2 drops any other `<`
/// or `<?`.
fn starts_markup(text: &str) -> bool {
    // Nearly every `<` starts a tag, so tags get by without decoding.
    if matches!(
        text.as_bytes().get(1),
        Some(b'/' | b'a'..=b'z' | b'A'..=b'Z')
    ) {
        return true;
    }
    let rest = &text[1..];
    rest.strip_prefix('?')
        .unwrap_or(rest)
        .starts_with(is_name_start)
        || rest.starts_with("!--")
        || rest.starts_with("![CDATA[")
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
        crate::work::add(1);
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

/// The line of a position that only grows, in text that is whole. [`Location`]
/// also goes back, for errors, and then counts from the start.
#[derive(Default)]
struct LineCount {
    line: u32,
    /// Where the line after `line` starts
    next: usize,
}

impl LineCount {
    /// Most positions are on the line of the last one, which costs no search.
    #[inline]
    fn at(&mut self, text: &str, position: usize) -> u32 {
        while position >= self.next {
            let start = self.next;
            self.line = self.line.saturating_add(1);
            self.next = memchr(b'\n', &text.as_bytes()[self.next..])
                .map_or(usize::MAX, |length| self.next + length + 1);
            crate::work::add(self.next.min(text.len()) - start);
        }
        self.line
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
        crate::work::add(position - self.position);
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
