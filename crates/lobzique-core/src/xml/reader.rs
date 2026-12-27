//! The cursor behind `XML::Reader`: libxml2's `xmlTextReader` over the events
//! of the tokenizer. It keeps the open elements and no tree. Looking ahead, for
//! the markup of an element, queues events that the cursor reads later.

use super::cursor::is_space;
use super::error::ParseError;
use super::events::Events;
use super::input::Input;
use super::parse::{Builder, ParseOptions, ParsedFragment, CHUNK};
use super::serialize::{is_xhtml, save_options, write};
use super::tokenizer::{Event, Tokenizer};
use super::uri;
use crate::dom::{Doctype, Document, DocumentKind, NamespaceDefinition, NodeId, QualName};
use html5ever::ns;
use std::collections::VecDeque;

/// Numbered as `xmlReaderTypes`. White space is always significant: libxml2 looks
/// for `xml:space` on the text itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReaderNodeType {
    None = 0,
    Element = 1,
    Text = 3,
    CData = 4,
    EntityReference = 5,
    ProcessingInstruction = 7,
    Comment = 8,
    DocumentType = 10,
    SignificantWhitespace = 14,
    EndElement = 15,
}

/// Numbered as `xmlTextReaderMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReaderState {
    Initial = 0,
    Interactive = 1,
    Error = 2,
    EndOfFile = 3,
}

/// The parse has failed. The last of the errors says why.
#[derive(Debug, PartialEq, Eq)]
pub struct ReadFailed;

struct Element {
    name: QualName,
    attributes: Vec<(QualName, String)>,
    namespaces: Vec<NamespaceDefinition>,
    is_empty: bool,
}

enum Current {
    None,
    /// The innermost open element
    Start,
    End,
    /// Something without content of its own
    Leaf(Event),
}

pub struct Reader {
    events: Events,
    /// Read ahead of the cursor
    queue: VecDeque<Event>,
    /// The start tags less the end tags in `queue`
    queued_depth: isize,
    open: Vec<Element>,
    current: Current,
    state: ReaderState,
    url: Option<String>,
    version: Option<String>,
    encoding: Option<String>,
    is_xhtml: bool,
    taken_errors: usize,
}

impl Reader {
    pub fn new(input: Input, options: ParseOptions, url: Option<String>) -> Reader {
        let mut reader = Reader::in_pieces(options, url);
        reader.feed(input);
        reader.finish();
        reader
    }

    /// Reads a document that [`Reader::feed`] gives.
    pub fn in_pieces(options: ParseOptions, url: Option<String>) -> Reader {
        Reader {
            events: Events::new(Tokenizer::in_pieces(options.huge), options),
            queue: VecDeque::new(),
            queued_depth: 0,
            open: Vec::new(),
            current: Current::None,
            state: ReaderState::Initial,
            url,
            version: None,
            encoding: None,
            is_xhtml: false,
            taken_errors: 0,
        }
    }

    /// Adds the next piece of the input.
    pub fn feed(&mut self, input: Input) {
        self.events.feed(input);
    }

    /// There is no more input.
    pub fn finish(&mut self) {
        self.events.finish();
    }

    /// Whether the last [`Reader::read`] or [`Reader::look_ahead`] stopped because
    /// the rest of the input is missing. It goes on when it is called again.
    pub fn needs_input(&self) -> bool {
        self.events.needs_input()
    }

    /// Whether [`Reader::look_ahead`] can go on with more input. Not while only a
    /// [`Reader::read`] that was given up waits for it.
    pub fn needs_input_ahead(&self) -> bool {
        self.needs_input() && self.is_looking_ahead()
    }

    fn is_looking_ahead(&self) -> bool {
        matches!(self.current, Current::Start) && self.queued_depth >= 0
    }

    /// Moves to the next node. `false` at the end, and if it
    /// [needs input](Reader::needs_input).
    pub fn read(&mut self) -> Result<bool, ReadFailed> {
        if self.state == ReaderState::Initial {
            self.state = ReaderState::Interactive;
            self.version = Some("1.0".to_owned());
        }
        if matches!(self.current, Current::End) {
            self.open.pop();
        }
        self.current = Current::None;
        while let Some(event) = self.next_event() {
            self.current = match event {
                Event::Declaration {
                    version, encoding, ..
                } => {
                    self.version = Some(version);
                    self.encoding = encoding;
                    continue;
                }
                Event::StartElement {
                    name,
                    attributes,
                    namespaces,
                    is_empty,
                } => {
                    self.open.push(Element {
                        name,
                        attributes,
                        namespaces,
                        is_empty,
                    });
                    Current::Start
                }
                Event::EndElement if self.open.last().is_some_and(|open| open.is_empty) => {
                    self.open.pop();
                    continue;
                }
                Event::EndElement => Current::End,
                Event::Doctype {
                    name,
                    public_id,
                    system_id,
                    internal_subset,
                } => {
                    self.is_xhtml = is_xhtml(&Doctype {
                        name: Vec::new(),
                        public_id: public_id.clone().map(String::into_bytes),
                        system_id: system_id.clone().map(String::into_bytes),
                        internal_subset: None,
                    });
                    Current::Leaf(Event::Doctype {
                        name,
                        public_id,
                        system_id,
                        internal_subset,
                    })
                }
                leaf => Current::Leaf(leaf),
            };
            return Ok(true);
        }
        if self.needs_input() {
            return Ok(false);
        }
        self.open.clear();
        if self.events.has_failed() {
            self.state = ReaderState::Error;
            return Err(ReadFailed);
        }
        self.state = ReaderState::EndOfFile;
        Ok(false)
    }

    fn next_event(&mut self) -> Option<Event> {
        let Some(event) = self.queue.pop_front() else {
            return self.events.next_event();
        };
        self.queued_depth -= depth_change(&event);
        Some(event)
    }

    /// The errors found since the last call.
    pub fn take_errors(&mut self) -> Vec<ParseError> {
        let errors = self.events.errors[self.taken_errors..].to_vec();
        self.taken_errors += errors.len();
        errors
    }

    pub fn state(&self) -> ReaderState {
        self.state
    }

    /// `None` before the first read.
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    /// The declared encoding, once read.
    pub fn encoding(&self) -> Option<&str> {
        self.encoding.as_deref()
    }

    pub fn node_type(&self) -> ReaderNodeType {
        match &self.current {
            Current::None => ReaderNodeType::None,
            Current::Start => ReaderNodeType::Element,
            Current::End => ReaderNodeType::EndElement,
            Current::Leaf(event) => match event {
                Event::Text { text, .. } if !text.bytes().all(is_space) => ReaderNodeType::Text,
                Event::Text { .. } => ReaderNodeType::SignificantWhitespace,
                Event::CData(_) => ReaderNodeType::CData,
                Event::Comment(_) => ReaderNodeType::Comment,
                Event::ProcessingInstruction { .. } => ReaderNodeType::ProcessingInstruction,
                Event::Doctype { .. } => ReaderNodeType::DocumentType,
                Event::Reference { .. } => ReaderNodeType::EntityReference,
                Event::Declaration { .. } | Event::StartElement { .. } | Event::EndElement => {
                    unreachable!("not leaves")
                }
            },
        }
    }

    /// `xml:lang` of the node or of its nearest ancestor with one.
    pub fn lang(&self) -> Option<&str> {
        self.xml_attributes("lang").next()
    }

    /// The `xml:` attributes with this local name around the node, the nearest
    /// first.
    fn xml_attributes(&self, name: &'static str) -> impl Iterator<Item = &str> {
        self.open_at_cursor()
            .iter()
            .rev()
            .filter_map(move |element| element.attribute(name, &ns!(xml)))
    }

    /// The elements that the current node is in, itself included.
    fn open_at_cursor(&self) -> &[Element] {
        match self.current {
            Current::None => &[],
            _ => &self.open,
        }
    }

    /// The element at the cursor, at its start or its end.
    fn element(&self) -> Option<&Element> {
        match self.current {
            Current::Start | Current::End => self.open.last(),
            Current::None | Current::Leaf(_) => None,
        }
    }

    pub fn depth(&self) -> usize {
        match self.current {
            Current::Start | Current::End => self.open.len() - 1,
            Current::None => 0,
            Current::Leaf(_) => self.open.len(),
        }
    }

    pub fn is_empty_element(&self) -> bool {
        match self.current {
            Current::Start => self.element().is_some_and(|element| element.is_empty),
            Current::End | Current::Leaf(_) => false,
            // The -1 of libxml2, which Nokogiri takes as true
            Current::None => true,
        }
    }

    pub fn name(&self) -> Option<String> {
        match &self.current {
            Current::Leaf(_) => self.local_name().map(str::to_owned),
            _ => {
                let name = &self.element()?.name;
                Some(match &name.prefix {
                    Some(prefix) => format!("{prefix}:{}", name.local),
                    None => name.local.to_string(),
                })
            }
        }
    }

    /// The whole name of a node that is not an element, as in libxml2.
    pub fn local_name(&self) -> Option<&str> {
        match &self.current {
            Current::Leaf(event) => Some(match event {
                Event::Text { .. } => "#text",
                Event::CData(_) => "#cdata-section",
                Event::Comment(_) => "#comment",
                Event::ProcessingInstruction { target, .. } => target,
                Event::Doctype { name, .. } | Event::Reference { name, .. } => name,
                Event::Declaration { .. } | Event::StartElement { .. } | Event::EndElement => {
                    unreachable!("not leaves")
                }
            }),
            _ => Some(&self.element()?.name.local),
        }
    }

    pub fn prefix(&self) -> Option<&str> {
        self.element()?.name.prefix.as_deref()
    }

    pub fn namespace_uri(&self) -> Option<&str> {
        let namespace = &self.element()?.name.ns;
        (!namespace.is_empty()).then_some(namespace)
    }

    /// Whether nodes of this type have values.
    pub fn has_value(&self) -> bool {
        matches!(&self.current, Current::Leaf(event)
            if !matches!(event, Event::Doctype { .. } | Event::Reference { .. }))
    }

    pub fn value(&self) -> Option<&str> {
        match &self.current {
            Current::Leaf(Event::Text { text, .. } | Event::CData(text) | Event::Comment(text)) => {
                Some(text)
            }
            Current::Leaf(Event::ProcessingInstruction { data, .. }) => {
                (!data.is_empty()).then_some(data)
            }
            _ => None,
        }
    }

    /// Whether there are attributes or namespace definitions. An end tag has
    /// those of its start tag, but [`Reader::attribute_count`] is 0 there.
    pub fn has_attributes(&self) -> bool {
        self.element()
            .is_some_and(|e| !e.attributes.is_empty() || !e.namespaces.is_empty())
    }

    pub fn attribute_count(&self) -> usize {
        match (&self.current, self.element()) {
            (Current::Start, Some(e)) => e.attributes.len() + e.namespaces.len(),
            _ => 0,
        }
    }

    /// The local name and value of each attribute.
    pub fn attributes(&self) -> impl Iterator<Item = (&str, &str)> {
        self.element()
            .into_iter()
            .flat_map(|element| &element.attributes)
            .map(|(name, value)| (&*name.local, &**value))
    }

    /// The prefix and URI of each namespace definition.
    pub fn namespaces(&self) -> impl Iterator<Item = (Option<&str>, &str)> {
        self.element()
            .into_iter()
            .flat_map(|element| &element.namespaces)
            .map(|definition| (definition.prefix.as_deref(), &*definition.href))
    }

    /// Counted from the namespace definitions on.
    pub fn attribute_at(&self, index: usize) -> Option<&str> {
        let namespaces = self.namespaces().map(|(_, href)| href);
        namespaces
            .chain(self.attributes().map(|(_, value)| value))
            .nth(index)
    }

    /// The value of the attribute or namespace definition with this qualified
    /// name.
    pub fn attribute(&self, name: &str) -> Option<&str> {
        let element = self.element()?;
        let defined = |wanted: Option<&str>| {
            self.namespaces()
                .find_map(|(prefix, href)| (prefix == wanted).then_some(href))
        };
        match name.split_once(':') {
            None if name == "xmlns" => defined(None),
            None | Some(("", _)) => element.attribute(name, ""),
            Some(("xmlns", prefix)) => defined(Some(prefix)),
            Some(("xml", local)) => element.attribute(local, &ns!(xml)),
            Some((prefix, local)) => {
                let namespace = self.open.iter().rev().find_map(|open| {
                    let mut definitions = open.namespaces.iter();
                    definitions.find(|definition| definition.prefix.as_deref() == Some(prefix))
                })?;
                element.attribute(local, &namespace.href)
            }
        }
    }

    /// `xmlNodeGetBase`: the `xml:base` attributes around the node, resolved
    /// against each other and the URL of the document.
    pub fn base_uri(&self) -> Option<String> {
        if matches!(self.current, Current::None) {
            return None;
        }
        let mut uri: Option<String> = None;
        for base in self.xml_attributes("base") {
            let resolved = uri::resolve(uri.as_deref(), base);
            if ["http://", "ftp://", "urn:"]
                .iter()
                .any(|scheme| resolved.starts_with(scheme))
            {
                return Some(resolved);
            }
            uri = Some(resolved);
        }
        match &self.url {
            Some(url) => Some(uri::resolve(uri.as_deref(), url)),
            None => uri,
        }
    }

    /// Reads ahead for the content of the current element, a chunk at a time.
    /// Returns false when all of it is there, when the input ends before it, and
    /// if it [needs input](Reader::needs_input).
    pub fn look_ahead(&mut self) -> bool {
        let end = self.events.progress() + CHUNK;
        while self.is_looking_ahead() {
            if self.events.progress() >= end {
                return true;
            }
            let Some(event) = self.events.next_event() else {
                return false;
            };
            self.queued_depth += depth_change(&event);
            self.queue.push_back(event);
        }
        false
    }

    /// The current node as XML. At an end tag its content is gone, as
    /// in libxml2. `None` with no current node.
    pub fn outer_xml(&mut self) -> Result<Option<Vec<u8>>, ReadFailed> {
        while self.look_ahead() {}
        let mut builder = Builder::new();
        match &self.current {
            Current::None => return Ok(None),
            Current::Leaf(Event::Doctype { .. }) => return Ok(Some(Vec::new())),
            Current::Leaf(event) => builder.add(event.clone()),
            Current::Start | Current::End => {
                let element = self.open.last().expect("the cursor is at an element");
                builder.add(Event::StartElement {
                    name: element.name.clone(),
                    attributes: element.attributes.clone(),
                    namespaces: element.namespaces.clone(),
                    is_empty: element.is_empty,
                });
                self.add_content(&mut builder)?;
            }
        }
        Ok(Some(self.write(builder)))
    }

    /// The content of the current node as XML, as [`Reader::outer_xml`].
    pub fn inner_xml(&mut self) -> Result<Option<Vec<u8>>, ReadFailed> {
        while self.look_ahead() {}
        if matches!(self.current, Current::None) {
            return Ok(None);
        }
        let mut builder = Builder::new();
        self.add_content(&mut builder)?;
        Ok(Some(self.write(builder)))
    }

    /// Adds what is in the current element and has been read ahead.
    fn add_content(&self, builder: &mut Builder) -> Result<(), ReadFailed> {
        if !matches!(self.current, Current::Start) {
            return Ok(());
        }
        let mut depth = 0;
        for event in &self.queue {
            depth += depth_change(event);
            if depth < 0 {
                return Ok(());
            }
            builder.add(event.clone());
        }
        Err(ReadFailed)
    }

    /// `xmlTextReaderDumpCopy` of each node. Copying defines the namespaces
    /// of the elements around it that it uses.
    fn write(&self, builder: Builder) -> Vec<u8> {
        let mut document = Document::new(DocumentKind::Xml);
        document.set_encoding(Some(b"UTF-8".to_vec()));
        let nodes: Vec<NodeId> = ParsedFragment(builder.document).import(&mut document);
        let options = if self.is_xhtml {
            save_options::AS_XHTML
        } else {
            0
        };
        let encoding = Some(&b"UTF-8"[..]);
        nodes
            .into_iter()
            .flat_map(|node| {
                write(&document, node, encoding, b"", options)
                    .expect("not HTML output")
                    .bytes
            })
            .collect()
    }
}

impl Element {
    fn attribute(&self, local: &str, namespace: &str) -> Option<&str> {
        self.attributes.iter().find_map(|(name, value)| {
            (&*name.local == local && &*name.ns == namespace).then_some(&**value)
        })
    }
}

fn depth_change(event: &Event) -> isize {
    match event {
        Event::StartElement { .. } => 1,
        Event::EndElement => -1,
        _ => 0,
    }
}
