//! The parser behind `XML::SAX`: the events of the tokenizer as libxml2's SAX2
//! callbacks have them. The caller feeds it input and delivers the events.
//! It keeps the names of the open elements and no tree.

use super::cursor::split_qualified_name;
use super::error::{Level, ParseError};
use super::input::Input;
use super::tokenizer::{Event, Tokenizer};
use crate::dom::QualName;
use std::collections::VecDeque;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct SaxName {
    pub local: String,
    pub prefix: Option<String>,
    pub uri: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SaxAttribute {
    pub name: SaxName,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SaxEvent {
    /// Only if the document has a declaration
    Declaration {
        version: String,
        encoding: Option<String>,
        standalone: Option<bool>,
    },
    StartDocument,
    StartElement {
        name: Arc<SaxName>,
        attributes: Vec<SaxAttribute>,
        /// The prefix and URI of each definition
        namespaces: Vec<(Option<String>, String)>,
    },
    EndElement(Arc<SaxName>),
    /// A part of the text between other events
    Characters(String),
    CData(String),
    Comment(String),
    ProcessingInstruction {
        target: String,
        data: Option<String>,
    },
    /// Comes after the events of the content.
    Reference {
        name: String,
        /// `None` for an entity that is not loaded
        content: Option<Arc<String>>,
    },
    /// Fatal ones end the parse.
    Error(ParseError),
}

pub struct SaxParser {
    tokenizer: Tokenizer,
    open: Vec<Arc<SaxName>>,
    has_started: bool,
    replaces_entities: bool,
    /// What was found along with the last event of the tokenizer
    queue: VecDeque<SaxEvent>,
}

impl Default for SaxParser {
    fn default() -> SaxParser {
        SaxParser::new()
    }
}

impl SaxParser {
    pub fn new() -> SaxParser {
        SaxParser {
            tokenizer: Tokenizer::for_sax(),
            open: Vec::new(),
            has_started: false,
            replaces_entities: false,
            queue: VecDeque::new(),
        }
    }

    /// The `HUGE` option: allows deeper trees.
    pub fn set_huge(&mut self, huge: bool) {
        self.tokenizer.set_huge(huge);
    }

    /// Without this option, as in libxml2, references are events and `&` is `&#38;`
    /// in the values of attributes, for handlers that decode them. Entities are
    /// expanded either way.
    pub fn set_replaces_entities(&mut self, replaces_entities: bool) {
        self.replaces_entities = replaces_entities;
    }

    /// Adds the next piece of the input.
    pub fn feed(&mut self, input: Input) {
        self.tokenizer.feed(input);
    }

    /// There is no more input.
    pub fn finish(&mut self) {
        self.tokenizer.finish();
    }

    /// Whether the last event is missing because the rest of the input is.
    pub fn needs_input(&self) -> bool {
        self.tokenizer.needs_input()
    }

    /// The line and column that were read up to.
    pub fn position(&mut self) -> (u64, u64) {
        self.tokenizer.position()
    }

    /// The next event. `None` at the end, after a fatal error, and if it
    /// [needs input](SaxParser::needs_input).
    pub fn next_event(&mut self) -> Option<SaxEvent> {
        loop {
            if let Some(event) = self.queue.pop_front() {
                return Some(event);
            }
            let event = match self.tokenizer.next_event() {
                Ok(Some(event)) => self.convert(event),
                Ok(None) => return None,
                Err(error) => Some(SaxEvent::Error(error)),
            };
            let is_declaration = matches!(event, Some(SaxEvent::Declaration { .. }));
            let starts = !std::mem::replace(&mut self.has_started, true);
            if starts && !is_declaration {
                self.queue.push_back(SaxEvent::StartDocument);
            }
            while let Some(error) = self.tokenizer.take_error() {
                self.queue.push_back(SaxEvent::Error(error));
            }
            self.queue.extend(event);
            if is_declaration {
                self.queue.push_back(SaxEvent::StartDocument);
            }
        }
    }

    /// `None` for what has no callback.
    fn convert(&mut self, event: Event) -> Option<SaxEvent> {
        Some(match event {
            Event::Declaration {
                version,
                encoding,
                standalone,
            } => SaxEvent::Declaration {
                version,
                encoding,
                standalone,
            },
            Event::Doctype { .. } => return None,
            Event::StartElement {
                name,
                attributes,
                namespaces,
                ..
            } => {
                let name = Arc::new(SaxName::new(name));
                self.open.push(Arc::clone(&name));
                SaxEvent::StartElement {
                    name,
                    attributes: attributes
                        .into_iter()
                        .map(|(name, value)| SaxAttribute {
                            name: SaxName::new(name),
                            value: if self.replaces_entities || !value.contains('&') {
                                value
                            } else {
                                value.replace('&', "&#38;")
                            },
                        })
                        .collect(),
                    namespaces: namespaces
                        .into_iter()
                        .map(|definition| {
                            let prefix = definition.prefix.map(|prefix| prefix.to_string());
                            (prefix, definition.href.to_string())
                        })
                        .collect(),
                }
            }
            Event::EndElement => SaxEvent::EndElement(self.open.pop().expect("an element is open")),
            Event::Text { text, .. } => SaxEvent::Characters(text),
            Event::CData(text) => SaxEvent::CData(text),
            Event::Comment(text) => SaxEvent::Comment(text),
            Event::ProcessingInstruction { target, data } => SaxEvent::ProcessingInstruction {
                target,
                data: (!data.is_empty()).then_some(data),
            },
            Event::Reference { .. } if self.replaces_entities => return None,
            Event::Reference { name, content } => SaxEvent::Reference { name, content },
        })
    }
}

impl SaxName {
    /// As in libxml2, an undefined prefix is still a prefix here.
    fn new(name: QualName) -> SaxName {
        if name.prefix.is_none() && name.ns.is_empty() {
            if let Ok((Some(prefix), local)) = split_qualified_name(&name.local) {
                return SaxName {
                    local: local.to_owned(),
                    prefix: Some(prefix.to_owned()),
                    uri: None,
                };
            }
        }
        SaxName {
            local: name.local.to_string(),
            prefix: name.prefix.map(|prefix| prefix.to_string()),
            uri: (!name.ns.is_empty()).then(|| name.ns.to_string()),
        }
    }
}

impl ParseError {
    pub fn is_fatal(&self) -> bool {
        self.level == Level::Fatal
    }
}
