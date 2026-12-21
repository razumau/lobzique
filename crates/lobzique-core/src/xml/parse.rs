//! The tree builder: the events of the [`Tokenizer`] into the arena.

use super::cursor::is_space;
use super::error::{Level, ParseError};
use super::input::Input;
use super::tokenizer::{Event, Tokenizer};
use crate::dom::{
    CopyDepth, Doctype, Document, DocumentKind, Namespace, NamespaceDefinition, NodeId, NodeKind,
    Prefix,
};

/// The parse options that the core reads, of Nokogiri's `ParseOptions`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ParseOptions {
    /// `NOBLANKS`: drops white space between elements.
    pub no_blanks: bool,
    /// `HUGE`: allows deeper trees.
    pub huge: bool,
}

/// The tree up to the first fatal error, which is then the last of `errors`.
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
pub struct DocumentParser(Builder);

impl DocumentParser {
    pub fn new(input: Input, options: ParseOptions) -> DocumentParser {
        let tokenizer = Tokenizer::new(input, options.huge);
        let mut builder = Builder::new(tokenizer, options);
        builder.document.set_version(Some(b"1.0".to_vec()));
        DocumentParser(builder)
    }

    /// Parses the next chunk. Returns false when the parse has ended.
    pub fn step(&mut self) -> bool {
        self.0.step()
    }

    pub fn finish(mut self) -> Parsed {
        while self.0.step() {}
        Parsed {
            document: self.0.document,
            errors: self.0.errors,
        }
    }
}

/// A fragment parse, like [`DocumentParser`]. It builds in a scratch document.
pub struct FragmentParser(Builder);

impl FragmentParser {
    /// Parses content with `namespaces` in scope.
    pub fn new(
        input: Input,
        namespaces: Vec<NamespaceDefinition>,
        options: ParseOptions,
    ) -> FragmentParser {
        let tokenizer = Tokenizer::for_fragment(input, options.huge, namespaces);
        FragmentParser(Builder::new(tokenizer, options))
    }

    /// Parses the next chunk. Returns false when the parse has ended.
    pub fn step(&mut self) -> bool {
        self.0.step()
    }

    pub fn finish(mut self) -> (ParsedFragment, Vec<ParseError>) {
        while self.0.step() {}
        (ParsedFragment(self.0.document), self.0.errors)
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
    let mut namespaces: Vec<NamespaceDefinition> = Vec::new();
    for namespace in scopes.into_iter().chain(used) {
        let prefix = namespace.prefix.map(Prefix::from);
        if namespaces.iter().all(|defined| defined.prefix != prefix) {
            let href = Namespace::from(namespace.href);
            namespaces.push(NamespaceDefinition { prefix, href });
        }
    }
    namespaces
}

/// The tree of a fragment, in a scratch document.
pub struct ParsedFragment(Document);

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
const CHUNK: usize = if cfg!(miri) { 1 << 8 } else { 1 << 16 };

struct Builder {
    tokenizer: Tokenizer,
    options: ParseOptions,
    document: Document,
    /// The open elements, after the document itself.
    open: Vec<Open>,
    /// White space that `no_blanks` drops, unless what follows makes it text.
    held_space: Option<String>,
    errors: Vec<ParseError>,
}

struct Open {
    node: NodeId,
    /// `xml:space="preserve"` is in effect.
    preserves_space: bool,
}

impl Builder {
    fn new(tokenizer: Tokenizer, options: ParseOptions) -> Builder {
        Builder {
            tokenizer,
            options,
            document: Document::new(DocumentKind::Xml),
            open: vec![Open {
                node: NodeId::DOCUMENT,
                preserves_space: false,
            }],
            held_space: None,
            errors: Vec::new(),
        }
    }

    fn step(&mut self) -> bool {
        let end = self.tokenizer.progress() + CHUNK;
        while self.tokenizer.progress() < end {
            let event = self.tokenizer.next_event();
            self.errors
                .extend(std::iter::from_fn(|| self.tokenizer.take_error()));
            match event {
                Ok(Some(event)) => self.add(event),
                Ok(None) => return false,
                Err(error) => {
                    self.errors.push(error);
                    return false;
                }
            }
        }
        true
    }

    fn current(&self) -> &Open {
        self.open.last().expect("the document stays open")
    }

    fn append(&mut self, node: NodeId) {
        self.document
            .append_child(self.current().node, node)
            .expect("the parser puts nodes where they can go");
    }

    fn append_text(&mut self, text: String) {
        let text = self.document.create_text(text.into_bytes());
        self.append(text);
    }

    fn add(&mut self, event: Event) {
        if let Some(space) = self.held_space.take() {
            // The whole content of an element, or next to a CDATA section
            let is_only_child = event == Event::EndElement
                && self.document.first_child(self.current().node).is_none();
            if is_only_child || matches!(event, Event::CData(_)) {
                self.append_text(space);
            }
        }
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
            } => {
                let node = self.document.create_element_defining(name, namespaces);
                self.append(node);
                let mut preserves_space = self.current().preserves_space;
                for (name, value) in attributes {
                    if &*name.local == "space" && name.prefix.as_deref() == Some("xml") {
                        preserves_space = value == "preserve";
                    }
                    let attribute = self.document.create_attribute(name, value.into_bytes());
                    self.document
                        .append_attribute(node, attribute)
                        .expect("an element takes attributes");
                }
                self.open.push(Open {
                    node,
                    preserves_space,
                });
            }
            Event::EndElement => {
                self.open.pop();
            }
            Event::Text {
                text,
                has_references,
            } => {
                let droppable = self.options.no_blanks
                    && !has_references
                    && !self.current().preserves_space
                    && text.bytes().all(is_space);
                if droppable && !self.follows_cdata() {
                    self.held_space = Some(text);
                } else {
                    self.append_text(text);
                }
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
        }
    }

    fn follows_cdata(&self) -> bool {
        self.document
            .last_child(self.current().node)
            .is_some_and(|last| matches!(self.document.node_kind(last), NodeKind::CData(_)))
    }
}
