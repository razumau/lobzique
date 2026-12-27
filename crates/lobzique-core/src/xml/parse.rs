//! The tree builder: the events of the [`Tokenizer`] into the arena.

use super::error::{Level, ParseError};
use super::events::Events;
use super::input::Input;
use super::tokenizer::{Event, Tokenizer};
use crate::dom::{
    CopyDepth, Doctype, Document, DocumentKind, Namespace, NamespaceDefinition, NodeId, NodeKind,
    Prefix,
};
use std::collections::HashSet;

/// The parse options that the core reads, of Nokogiri's `ParseOptions`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ParseOptions {
    /// `NOBLANKS`: drops white space between elements.
    pub no_blanks: bool,
    /// `HUGE`: allows deeper trees.
    pub huge: bool,
    /// `RECOVER`: goes on after the fatal errors that libxml2 recovers from
    /// without losing what follows. Only the tree builder reads it.
    pub recover: bool,
}

/// The tree up to the fatal error that ended the parse, if one did. That error
/// is then the last of `errors`.
#[derive(Clone, Debug)]
pub struct Parsed {
    pub document: Document,
    pub errors: Vec<ParseError>,
}

impl Parsed {
    pub fn is_well_formed(&self) -> bool {
        self.errors.iter().all(|error| error.level != Level::Fatal)
    }
}

pub fn parse_document(input: Input, options: ParseOptions) -> Parsed {
    DocumentParser::new(input, options).finish()
}

/// A document parse that runs a chunk at a time, so that the caller can do other
/// work between chunks.
pub struct DocumentParser {
    events: Events,
    builder: Builder,
}

impl DocumentParser {
    pub fn new(input: Input, options: ParseOptions) -> DocumentParser {
        let mut tokenizer = Tokenizer::new(input, options.huge);
        tokenizer.set_recover(options.recover);
        let mut builder = Builder::new();
        builder.document.set_version(Some(b"1.0".to_vec()));
        DocumentParser {
            events: Events::new(tokenizer, options).tracking_lines(),
            builder,
        }
    }

    /// Parses the next chunk. Returns false when the parse has ended.
    pub fn step(&mut self) -> bool {
        self.builder.add_chunk(&mut self.events)
    }

    pub fn finish(mut self) -> Parsed {
        while self.step() {}
        Parsed {
            document: self.builder.document,
            errors: self.events.errors,
        }
    }
}

/// A fragment parse, like [`DocumentParser`]. It builds in a scratch document.
pub struct FragmentParser {
    events: Events,
    builder: Builder,
}

impl FragmentParser {
    /// Parses content with `namespaces` in scope.
    pub fn new(
        input: Input,
        namespaces: Vec<NamespaceDefinition>,
        options: ParseOptions,
    ) -> FragmentParser {
        let mut tokenizer = Tokenizer::for_fragment(input, options.huge, namespaces);
        tokenizer.set_recover(options.recover);
        FragmentParser {
            events: Events::new(tokenizer, options).tracking_lines(),
            builder: Builder::new(),
        }
    }

    /// Parses the next chunk. Returns false when the parse has ended.
    pub fn step(&mut self) -> bool {
        self.builder.add_chunk(&mut self.events)
    }

    pub fn finish(mut self) -> (ParsedFragment, Vec<ParseError>) {
        while self.step() {}
        (ParsedFragment(self.builder.document), self.events.errors)
    }
}

/// The namespaces that content of `context` can use.
pub fn namespaces_in_scope(document: &Document, context: NodeId) -> Vec<NamespaceDefinition> {
    // The scopes lack a namespace that an element uses but nothing defines.
    let used = std::iter::once(context)
        .chain(document.ancestors(context))
        .filter(|&id| matches!(document.node_kind(id), NodeKind::Element(_)))
        .filter_map(|id| document.namespace(id));
    let scopes = document.namespace_scopes(context);
    let mut namespaces = Vec::new();
    let mut seen = HashSet::new();
    for namespace in scopes.into_iter().chain(used) {
        if seen.insert(namespace.prefix) {
            let prefix = namespace.prefix.map(Prefix::from);
            let href = Namespace::from(namespace.href);
            namespaces.push(NamespaceDefinition { prefix, href });
        }
    }
    namespaces
}

/// The tree of a fragment, in a scratch document.
pub struct ParsedFragment(pub(super) Document);

impl ParsedFragment {
    /// Copies the top-level nodes into `document`, unlinked. Each defines
    /// the namespaces of the context that it uses.
    pub fn import(&self, document: &mut Document) -> Vec<NodeId> {
        self.0
            .children(NodeId::DOCUMENT)
            .filter_map(|child| document.import(&self.0, child, CopyDepth::Deep))
            .collect()
    }
}

/// A step ends after about this many bytes. Fewer under Miri, as for HTML.
pub(super) const CHUNK: usize = if cfg!(miri) { 1 << 8 } else { 1 << 16 };

/// Appends what events stand for to a document.
pub(super) struct Builder {
    pub document: Document,
    /// The document itself, then the open elements.
    open: Vec<NodeId>,
    line: u32,
}

impl Builder {
    pub fn new() -> Builder {
        Builder {
            document: Document::new(DocumentKind::Xml),
            open: vec![NodeId::DOCUMENT],
            line: 0,
        }
    }

    /// Returns false when the events have ended.
    fn add_chunk(&mut self, events: &mut Events) -> bool {
        let end = events.progress() + CHUNK;
        while events.progress() < end {
            match events.next_event() {
                Some(event) => {
                    self.line = events.line;
                    self.add(event);
                }
                None => return false,
            }
        }
        true
    }

    fn append(&mut self, node: NodeId) {
        self.document.set_line(node, self.line);
        self.document
            .append_child(*self.open.last().expect("the document stays open"), node)
            .expect("the parser puts nodes where they can go");
    }

    pub fn add(&mut self, event: Event) {
        match event {
            Event::Declaration {
                version,
                encoding,
                standalone,
            } => {
                self.document.set_version(Some(version.into_bytes()));
                self.document.set_encoding(encoding.map(String::into_bytes));
                self.document.set_standalone(standalone);
            }
            Event::Doctype {
                name,
                public_id,
                system_id,
                internal_subset,
            } => {
                let doctype = self.document.create_doctype(Doctype {
                    name: name.into_bytes(),
                    public_id: public_id.map(String::into_bytes),
                    system_id: system_id.map(String::into_bytes),
                    internal_subset: internal_subset.map(String::into_bytes),
                });
                self.append(doctype);
            }
            Event::StartElement {
                name,
                attributes,
                namespaces,
                ..
            } => {
                let node = self.document.create_element_defining(name, namespaces);
                self.append(node);
                for (name, value) in attributes {
                    let attribute = self.document.create_attribute(name, value.into_bytes());
                    self.document
                        .append_attribute(node, attribute)
                        .expect("an element takes attributes");
                }
                self.open.push(node);
            }
            Event::EndElement => {
                self.open.pop();
            }
            Event::Text { text, .. } => {
                let text = self.document.create_text(text.into_bytes());
                self.append(text);
            }
            Event::CData(text) => {
                let cdata = self.document.create_cdata(text.into_bytes());
                self.append(cdata);
            }
            Event::Comment(text) => {
                let comment = self.document.create_comment(text.into_bytes());
                self.append(comment);
            }
            Event::ProcessingInstruction { target, data } => {
                let instruction = self
                    .document
                    .create_processing_instruction(target.into_bytes(), data.into_bytes());
                self.append(instruction);
            }
            Event::Reference { name, .. } => {
                let reference = self.document.create_entity_reference(name.into_bytes());
                self.append(reference);
            }
        }
    }
}
