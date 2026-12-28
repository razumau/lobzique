//! html5ever's tree builder writes into the arena. Limits and output follow
//! Nokogiri's gumbo binding (`ext/nokogiri/gumbo.c`).

use super::{is_html, VOID_ELEMENTS};
use crate::dom::{CopyDepth, Doctype, Document, DocumentKind, NodeId, NodeKind, QualName};
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{
    self, BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use html5ever::tree_builder::{
    create_element, ElemName, ElementFlags, NodeOrText, Tracer, TreeBuilder, TreeBuilderOpts,
    TreeSink,
};
use html5ever::{local_name, ns, Attribute, LocalName, Namespace, Prefix, TokenizerResult};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fmt;

/// Limits as Nokogiri passes them to gumbo. `None` means no limit.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub max_attributes: Option<usize>,
    pub max_errors: Option<usize>,
    /// `None` also lifts the limit on cloned formatting elements, as in gumbo.
    pub max_tree_depth: Option<usize>,
    pub parse_noscript_content_as_text: bool,
    /// Keeps a U+FEFF at the start of the input. Gumbo drops it. libxml2 keeps
    /// it, because its decoder removes the byte order mark itself.
    /// An in-context parse removes none.
    pub keep_bom: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum QuirksMode {
    NoQuirks = 0,
    Quirks = 1,
    LimitedQuirks = 2,
}

impl From<html5ever::tree_builder::QuirksMode> for QuirksMode {
    fn from(mode: html5ever::tree_builder::QuirksMode) -> QuirksMode {
        use html5ever::tree_builder::QuirksMode as Html5ever;
        match mode {
            Html5ever::NoQuirks => QuirksMode::NoQuirks,
            Html5ever::Quirks => QuirksMode::Quirks,
            Html5ever::LimitedQuirks => QuirksMode::LimitedQuirks,
        }
    }
}

impl From<QuirksMode> for html5ever::tree_builder::QuirksMode {
    fn from(mode: QuirksMode) -> html5ever::tree_builder::QuirksMode {
        use html5ever::tree_builder::QuirksMode as Html5ever;
        match mode {
            QuirksMode::NoQuirks => Html5ever::NoQuirks,
            QuirksMode::Quirks => Html5ever::Quirks,
            QuirksMode::LimitedQuirks => Html5ever::LimitedQuirks,
        }
    }
}

/// A limit was exceeded. Gumbo then returns no tree. It displays as the status
/// string of gumbo, which Nokogiri raises as an `ArgumentError`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitError {
    TooManyAttributes,
    TreeTooDeep,
    TooManyClones,
}

impl fmt::Display for LimitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            LimitError::TooManyAttributes => "Attributes per element limit exceeded",
            LimitError::TreeTooDeep => "Document tree depth limit exceeded",
            LimitError::TooManyClones => "Cloned formatting elements limit exceeded",
        })
    }
}

impl std::error::Error for LimitError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub line: u64,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct Parsed {
    pub quirks_mode: QuirksMode,
    pub errors: Vec<ParseError>,
}

/// Input that is not UTF-8 is decoded lossily, as gumbo does.
pub fn parse_document(input: &[u8], options: &Options) -> Result<(Document, Parsed), LimitError> {
    DocumentParser::new(input.to_vec(), options).finish()
}

/// A document parse that runs one chunk of input at a time, so that the caller
/// can do other work between chunks.
pub struct DocumentParser(Run);

impl DocumentParser {
    pub fn new(input: Vec<u8>, options: &Options) -> DocumentParser {
        let sink = Sink::new(options, options.max_tree_depth);
        let builder = TreeBuilder::new(sink, tree_builder_options(options, QuirksMode::NoQuirks));
        DocumentParser(Run::new(builder, input, options, None))
    }

    /// Parses the next chunk. Returns false when no input remains or a limit
    /// was exceeded.
    pub fn step(&mut self) -> bool {
        self.0.step()
    }

    pub fn finish(self) -> Result<(Document, Parsed), LimitError> {
        let (mut document, parsed) = self.0.finish()?;
        let roots: Vec<_> = document.element_children(NodeId::DOCUMENT).collect();
        for root in roots {
            define_namespaces(&mut document, root);
        }
        Ok((document, parsed))
    }
}

/// The context of a fragment parse, as Nokogiri's `Gumbo.fragment` finds
/// it from its `context` argument.
#[derive(Clone, Debug)]
pub struct Context {
    name: QualName,
    encoding: Option<Vec<u8>>,
    has_form_ancestor: bool,
    quirks_mode: QuirksMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextNamespace {
    Html,
    Svg,
    MathMl,
}

impl Context {
    /// Gumbo looks up context names without case. They are matched here
    /// in the case that html5ever expects.
    pub fn new(namespace: ContextNamespace, name: &str) -> Context {
        let lower = name.to_ascii_lowercase();
        let (namespace, local) = match namespace {
            ContextNamespace::Html => (ns!(html), LocalName::from(lower)),
            ContextNamespace::Svg if lower == "foreignobject" => {
                (ns!(svg), local_name!("foreignObject"))
            }
            ContextNamespace::Svg => (ns!(svg), LocalName::from(lower)),
            ContextNamespace::MathMl => (ns!(mathml), LocalName::from(lower)),
        };
        Context {
            name: QualName::new(None, namespace, local),
            encoding: None,
            has_form_ancestor: false,
            quirks_mode: QuirksMode::NoQuirks,
        }
    }

    pub fn with_encoding(mut self, encoding: Option<Vec<u8>>) -> Context {
        self.encoding = encoding;
        self
    }

    pub fn with_form_ancestor(mut self, has_form_ancestor: bool) -> Context {
        self.has_form_ancestor = has_form_ancestor;
        self
    }

    pub fn with_quirks_mode(mut self, quirks_mode: QuirksMode) -> Context {
        self.quirks_mode = quirks_mode;
        self
    }

    /// The context that `Gumbo.fragment` uses for a node of any kind: its name
    /// and namespace, the `encoding` of an `annotation-xml`,
    /// and whether the node or an element above it is a `form`. The caller sets
    /// the quirks mode, because `Gumbo.fragment` takes it from the document
    /// of the fragment.
    pub fn of_node(document: &Document, node: NodeId) -> Result<Context, ContextError> {
        let name = document.node_name(node).ok_or(ContextError::NoName)?;
        let namespace = context_namespace(document, node).ok_or_else(|| {
            let href = document.namespace(node).map(|namespace| namespace.href);
            ContextError::UnknownNamespace(href.unwrap_or_default().to_owned())
        })?;
        let annotation_xml =
            namespace == ContextNamespace::MathMl && name.eq_ignore_ascii_case(b"annotation-xml");
        let encoding = annotation_xml
            .then(|| document.attribute_value(node, b"encoding"))
            .flatten();
        Ok(Context::new(namespace, &String::from_utf8_lossy(name))
            .with_encoding(encoding.map(<[u8]>::to_vec))
            .with_form_ancestor(has_form_ancestor(document, node)))
    }

    /// The context that `Node#in_context` parses in: the nearest element
    /// at or above `node`. It is `body` when there is none, or when the element
    /// is in a namespace that the parser has no rules for. If the document was
    /// `parsed`, the quirks mode is the one of the doctype,
    /// as for `Gumbo.fragment` with a node.
    pub fn for_node(document: &Document, node: NodeId, parsed: bool) -> Context {
        let element = std::iter::once(node)
            .chain(document.ancestors(node))
            .find(|&id| matches!(document.node_kind(id), NodeKind::Element(_)));
        let body = Context::new(ContextNamespace::Html, "body");
        let context = match element {
            Some(element) => Context::of_node(document, element)
                .unwrap_or_else(|_| body.with_form_ancestor(has_form_ancestor(document, element))),
            None => body,
        };
        let quirks_mode = if parsed {
            doctype_quirks_mode(document)
        } else {
            QuirksMode::NoQuirks
        };
        context.with_quirks_mode(quirks_mode)
    }
}

/// Why `Context::of_node` refuses a node. `Gumbo.fragment` refuses the same.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextError {
    /// A document, fragment or CDATA section. Its `name` is nil.
    NoName,
    /// A namespace that the parser has no rules for, given by its href.
    UnknownNamespace(String),
}

/// The quirks mode of a fragment parsed in the context of a node of the parsed
/// `document`: the mode of its doctype, or quirks without a doctype.
pub fn doctype_quirks_mode(document: &Document) -> QuirksMode {
    let doctype = document
        .doctype()
        .and_then(|id| match document.node_kind(id) {
            NodeKind::Doctype(doctype) => Some(doctype),
            _ => None,
        });
    match doctype {
        None => QuirksMode::Quirks,
        Some(doctype) => quirks_mode_for_doctype(
            Some(&doctype.name),
            doctype.public_id.as_deref(),
            doctype.system_id.as_deref(),
        ),
    }
}

/// Port of `lookup_namespace` of gumbo.c. `None` for a namespace
/// that the parser has no rules for.
fn context_namespace(document: &Document, element: NodeId) -> Option<ContextNamespace> {
    let Some(namespace) = document.namespace(element) else {
        return Some(ContextNamespace::Html);
    };
    match namespace.href {
        "http://www.w3.org/1999/xhtml" => Some(ContextNamespace::Html),
        "http://www.w3.org/1998/Math/MathML" => Some(ContextNamespace::MathMl),
        "http://www.w3.org/2000/svg" => Some(ContextNamespace::Svg),
        _ => None,
    }
}

fn has_form_ancestor(document: &Document, node: NodeId) -> bool {
    let is_form = |id| {
        matches!(document.node_kind(id), NodeKind::Element(element)
            if element.name.local.eq_ignore_ascii_case(&local_name!("form")))
    };
    std::iter::once(node)
        .chain(document.ancestors(node))
        .any(|id| is_form(id) && context_namespace(document, id) == Some(ContextNamespace::Html))
}

pub fn parse_fragment(
    document: &mut Document,
    fragment: NodeId,
    input: &[u8],
    context: &Context,
    options: &Options,
) -> Result<Parsed, LimitError> {
    let parsed = FragmentParser::new(input.to_vec(), context, options).finish()?;
    Ok(parsed.append_to(document, fragment))
}

/// Parses a fragment in `context`. Returns its top-level nodes, each unlinked
/// from its parent and siblings.
pub fn parse_in_context(
    document: &mut Document,
    input: &[u8],
    context: &Context,
    options: &Options,
) -> Result<(Vec<NodeId>, Parsed), LimitError> {
    let parsed = FragmentParser::new(input.to_vec(), context, options).finish()?;
    Ok(parsed.import(document))
}

/// A fragment parse that runs one chunk of input at a time, like
/// [`DocumentParser`]. It builds in its own scratch document. The scaffolding
/// of the parser (an html root, the context and form elements) and the nodes
/// of a failed parse never reach the target document.
pub struct FragmentParser(Run);

impl FragmentParser {
    pub fn new(input: Vec<u8>, context: &Context, options: &Options) -> FragmentParser {
        // The tree has an html element above the fragment nodes, as in gumbo.
        let max_tree_depth = options.max_tree_depth.map(|depth| depth.saturating_add(1));
        let sink = Sink::new(options, max_tree_depth);
        // The tree builder starts in this mode and never sets it in a fragment.
        sink.quirks_mode.set(context.quirks_mode);

        let mut attributes = Vec::new();
        if let Some(encoding) = &context.encoding {
            attributes.push(Attribute {
                name: QualName::new(None, ns!(), local_name!("encoding")),
                value: StrTendril::from_slice(&String::from_utf8_lossy(encoding)),
            });
        }
        let context_element = create_element(&sink, context.name.clone(), attributes);
        let form = context.has_form_ancestor.then(|| {
            let name = QualName::new(None, ns!(html), local_name!("form"));
            create_element(&sink, name, Vec::new())
        });
        let builder = TreeBuilder::new_for_fragment(
            sink,
            context_element,
            form,
            tree_builder_options(options, context.quirks_mode),
        );
        let initial_state =
            builder.tokenizer_state_for_context_elem(options.parse_noscript_content_as_text);
        FragmentParser(Run::new(builder, input, options, Some(initial_state)))
    }

    /// Parses the next chunk. Returns false when no input remains or a limit
    /// was exceeded.
    pub fn step(&mut self) -> bool {
        self.0.step()
    }

    pub fn finish(self) -> Result<ParsedFragment, LimitError> {
        let (scratch, parsed) = self.0.finish()?;
        Ok(ParsedFragment { scratch, parsed })
    }
}

pub struct ParsedFragment {
    scratch: Document,
    parsed: Parsed,
}

impl ParsedFragment {
    /// Copies the top-level nodes into `document`, unlinked. The copies use
    /// the names and namespace definitions that `document` writes.
    pub fn import(self, document: &mut Document) -> (Vec<NodeId>, Parsed) {
        let scratch = &self.scratch;
        let root = scratch.first_child(NodeId::DOCUMENT);
        let nodes = root
            .into_iter()
            .flat_map(|root| scratch.children(root))
            .filter_map(|child| document.import(scratch, child, CopyDepth::Deep))
            .collect();
        (nodes, self.parsed)
    }

    pub fn append_to(self, document: &mut Document, fragment: NodeId) -> Parsed {
        let (nodes, parsed) = self.import(document);
        for node in nodes {
            if document.append_child(fragment, node).is_err() {
                break;
            }
        }
        parsed
    }
}

/// The binding of gumbo defines the foreign namespaces of a top-level element
/// and its descendants on that element. This puts them in scope as libxml2
/// needs.
fn define_namespaces(document: &mut Document, root: NodeId) {
    let mut used = Vec::new();
    for element in std::iter::once(root).chain(document.descendants(root)) {
        let attributes = document.attributes(element).iter().copied();
        for node in std::iter::once(element).chain(attributes) {
            let Some(namespace) = document.namespace(node) else {
                continue;
            };
            // libxml2 binds `xml` without a definition.
            let Some(prefix) = namespace.prefix.filter(|&prefix| prefix != "xml") else {
                continue;
            };
            if used
                .iter()
                .all(|(defined, _): &(Prefix, _)| **defined != *prefix)
            {
                used.push((Prefix::from(prefix), Namespace::from(namespace.href)));
            }
        }
    }
    for (prefix, href) in used {
        document.define_namespace(root, Some(prefix), href);
    }
}

/// The quirks mode of a doctype. Nokogiri computes it for a fragment parsed
/// in the context of a node of a parsed document.
pub fn quirks_mode_for_doctype(
    name: Option<&[u8]>,
    public_id: Option<&[u8]>,
    system_id: Option<&[u8]>,
) -> QuirksMode {
    let tendril = |bytes: Option<&[u8]>| {
        bytes.map(|bytes| StrTendril::from_slice(&String::from_utf8_lossy(bytes)))
    };
    let doctype = tokenizer::Doctype {
        name: tendril(name),
        public_id: tendril(public_id),
        system_id: tendril(system_id),
        force_quirks: false,
    };
    // A tree builder in its initial mode decides the quirks mode
    // from the doctype token, with the same table as for documents.
    let options = Options::default();
    let sink = Sink::new(&options, None);
    let builder = TreeBuilder::new(sink, tree_builder_options(&options, QuirksMode::NoQuirks));
    let _ = builder.process_token(Token::DoctypeToken(doctype), 1);
    builder.sink.quirks_mode.get()
}

fn tree_builder_options(options: &Options, quirks_mode: QuirksMode) -> TreeBuilderOpts {
    TreeBuilderOpts {
        // Gumbo parses noscript content as markup, unless told not to.
        scripting_enabled: options.parse_noscript_content_as_text,
        quirks_mode: quirks_mode.into(),
        ..TreeBuilderOpts::default()
    }
}

/// Input goes to the tokenizer in pieces. Parsing then stops soon after a limit
/// is exceeded, and no tendril grows past its 32-bit length. The chunk
/// is smaller under Miri, so that tests can cross chunks quickly.
pub(super) const CHUNK: usize = if cfg!(miri) { 1 << 8 } else { 1 << 16 };

/// Each line is fed on its own, because the line number of html5ever is that of
/// the end of a token and misses the line breaks before an attribute value.
/// A character token then never spans lines.
struct Run {
    tokenizer: Tokenizer<Tokens>,
    queue: BufferQueue,
    input: String,
    fed: usize,
}

impl Run {
    fn new(
        builder: TreeBuilder<NodeId, Sink>,
        input: Vec<u8>,
        options: &Options,
        initial_state: Option<tokenizer::states::State>,
    ) -> Run {
        let input = String::from_utf8(input)
            .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned());
        let max_cloned_bytes = options.max_tree_depth.map(|_| {
            CLONED_BYTES_PER_INPUT_BYTE
                .saturating_mul(input.len())
                .saturating_add(CLONED_BYTES_ALLOWANCE)
        });
        let tokenizer = Tokenizer::new(
            Tokens {
                builder,
                max_attributes: options.max_attributes,
                max_cloned_bytes,
                exceeded: Cell::new(false),
                line: Cell::new(1),
                next_start: Cell::new(1),
                formatting: RefCell::default(),
                prune_formatting_at: Cell::new(MIN_PRUNED_FORMATTING),
            },
            TokenizerOpts {
                initial_state,
                discard_bom: !options.keep_bom,
                ..TokenizerOpts::default()
            },
        );
        Run {
            tokenizer,
            queue: BufferQueue::default(),
            input,
            fed: 0,
        }
    }

    fn step(&mut self) -> bool {
        let rest = &self.input[self.fed..];
        if rest.is_empty() || self.tokenizer.sink.limit_error().is_some() {
            return false;
        }
        let mut end = rest.len().min(CHUNK);
        while !rest.is_char_boundary(end) {
            end += 1;
        }
        let chunk = StrTendril::from_slice(&rest[..end]);
        let mut fed = 0;
        while fed < end {
            let line = line_length(&rest.as_bytes()[fed..]);
            let length = line.unwrap_or(end).min(end - fed);
            // Both are less than the length of the chunk.
            self.queue
                .push_back(chunk.subtendril(fed as u32, length as u32));
            while !matches!(self.tokenizer.feed(&self.queue), TokenizerResult::Done) {}
            if line == Some(length) {
                let line = &self.tokenizer.sink.line;
                line.set(line.get().saturating_add(1));
            }
            fed += length;
        }
        self.fed += end;
        true
    }

    fn finish(mut self) -> Result<(Document, Parsed), LimitError> {
        while self.step() {}
        self.tokenizer.end();

        let tokens = self.tokenizer.sink;
        if let Some(error) = tokens.limit_error() {
            return Err(error);
        }
        let sink = tokens.builder.sink;
        let parsed = Parsed {
            quirks_mode: sink.quirks_mode.get(),
            errors: sink.errors.into_inner(),
        };
        Ok((sink.document.into_inner(), parsed))
    }
}

/// The length of the first line with its line break, `None` if that isn't
/// in the next [`CHUNK`] bytes.
fn line_length(input: &[u8]) -> Option<usize> {
    let end = input
        .iter()
        .take(CHUNK)
        .position(|&byte| byte == b'\n' || byte == b'\r')?;
    let crlf = input[end..].starts_with(b"\r\n");
    Some(end + 1 + usize::from(crlf))
}

/// Gumbo's `kClonedBytesAllowance` and `kClonedBytesPerInputByte`
const CLONED_BYTES_ALLOWANCE: usize = 32 * 1024 * 1024;
const CLONED_BYTES_PER_INPUT_BYTE: usize = 128;
/// `sizeof(GumboNode)` and `sizeof(GumboAttribute)` on 64-bit platforms, so that
/// the limit is where Nokogiri has it
const GUMBO_NODE_BYTES: usize = 160;
const GUMBO_ATTRIBUTE_BYTES: usize = 152;

/// What gumbo's `clone_node` counts for an element
fn gumbo_bytes(attributes: &[Attribute]) -> usize {
    let attributes = attributes.iter().map(|attribute| {
        GUMBO_ATTRIBUTE_BYTES + attribute.name.local.len() + 1 + attribute.value.len() + 1
    });
    GUMBO_NODE_BYTES + attributes.sum::<usize>()
}

/// The elements that the parser clones
fn is_formatting(name: &LocalName) -> bool {
    matches!(
        *name,
        local_name!("a")
            | local_name!("b")
            | local_name!("big")
            | local_name!("code")
            | local_name!("em")
            | local_name!("font")
            | local_name!("i")
            | local_name!("nobr")
            | local_name!("s")
            | local_name!("small")
            | local_name!("strike")
            | local_name!("strong")
            | local_name!("tt")
            | local_name!("u")
    )
}

/// Passes tokens to the tree builder and counts the attributes. Gumbo's
/// tokenizer refuses a tag with more distinct attributes than the limit.
/// The tokenizer of html5ever has already dropped the duplicates.
struct Tokens {
    builder: TreeBuilder<NodeId, Sink>,
    max_attributes: Option<usize>,
    max_cloned_bytes: Option<usize>,
    exceeded: Cell<bool>,
    /// The line that is being fed
    line: Cell<u32>,
    /// The line after the last token
    next_start: Cell<u32>,
    /// Formatting elements that the tree builder may clone, by their start tags
    formatting: RefCell<Vec<NodeId>>,
    prune_formatting_at: Cell<usize>,
}

/// How long `Tokens::formatting` gets before it is pruned the first time
const MIN_PRUNED_FORMATTING: usize = 16;

/// Collects the elements that the tree builder still holds.
#[derive(Default)]
struct Held(RefCell<HashSet<NodeId>>);

impl Tracer for Held {
    type Handle = NodeId;

    fn trace_handle(&self, node: &NodeId) {
        crate::work::add(1);
        self.0.borrow_mut().insert(*node);
    }
}

impl Tokens {
    fn limit_error(&self) -> Option<LimitError> {
        if self.exceeded.get() {
            Some(LimitError::TooManyAttributes)
        } else if self.builder.sink.too_deep.get() {
            Some(LimitError::TreeTooDeep)
        } else if self
            .max_cloned_bytes
            .is_some_and(|max| self.builder.sink.cloned_bytes.get() > max)
        {
            Some(LimitError::TooManyClones)
        } else {
            None
        }
    }

    /// Sets the line where the token starts, for the nodes it makes.
    fn start_token(&self, token: &Token) {
        let line = self.line.get();
        let (start, next) = match token {
            Token::ParseError(_) => return,
            Token::CharacterTokens(text) if text.ends_with('\n') => (line, line.saturating_add(1)),
            Token::CharacterTokens(_) | Token::NullCharacterToken | Token::EOFToken => (line, line),
            // `next_start` is a line late after a line feed from `&#10;`.
            _ => (self.next_start.get().min(line), line),
        };
        self.next_start.set(next);
        let sink = &self.builder.sink;
        sink.token_line.set(start);
        sink.formatting_made.borrow_mut().clear();
        let is_text = matches!(token, Token::CharacterTokens(_));
        let is_null = matches!(token, Token::NullCharacterToken);
        sink.in_text_token.set(is_text || is_null);
        if is_text && sink.pending_text_line.get().is_none() {
            sink.pending_text_line.set(Some(start));
        }
    }

    /// Gives clones of formatting elements the line of the tag they come from,
    /// as gumbo does. html5ever doesn't tell which element it clones, so this
    /// finds the last one with the same name and attributes.
    fn finish_token(&self, formatting_tag: Option<(TagKind, LocalName)>) {
        let sink = &self.builder.sink;
        if !sink.in_text_token.get() {
            sink.pending_text_line.set(None);
        }
        let mut made = sink.formatting_made.borrow_mut();
        if made.is_empty() && formatting_tag.is_none() {
            return;
        }
        let mut formatting = self.formatting.borrow_mut();
        let mut document = sink.document.borrow_mut();
        let own = match formatting_tag {
            Some((TagKind::StartTag, _)) => made.pop(),
            // The adoption agency clones from the innermost element outwards.
            // Reconstruction goes the other way.
            Some((TagKind::EndTag, _)) => {
                made.reverse();
                None
            }
            None => None,
        };
        let mut end = formatting.len();
        for &clone in made.iter().rev() {
            let original = |range: &[NodeId]| {
                range.iter().rposition(|&element| {
                    crate::work::add(1);
                    same_tag(&document, element, clone)
                })
            };
            if let Some(index) = original(&formatting[..end]).or_else(|| original(&formatting)) {
                end = index;
                let line = document.line(formatting[index]);
                document.set_line(clone, line);
            }
        }
        if let Some((kind, name)) = formatting_tag {
            // These start tags close an open element of the same name.
            let reopens = own.is_some() && matches!(name, local_name!("a") | local_name!("nobr"));
            let closes = kind == TagKind::EndTag || reopens;
            let closed = closes.then(|| {
                formatting.iter().rposition(|&element| {
                    crate::work::add(1);
                    matches!(document.node_kind(element), NodeKind::Element(e) if e.name.local == name)
                })
            });
            if let Some(index) = closed.flatten() {
                formatting.remove(index);
            }
        }
        if let Some(own) = own {
            formatting.push(own);
            // The tree builder also forgets elements without an end tag, such as
            // those in a table cell that closes.
            if formatting.len() >= self.prune_formatting_at.get() {
                let held = Held::default();
                self.builder.trace_handles(&held);
                let held = held.0.into_inner();
                formatting.retain(|element| held.contains(element));
                let next = MIN_PRUNED_FORMATTING.max(2 * formatting.len());
                self.prune_formatting_at.set(next);
            }
        }
    }
}

fn same_tag(document: &Document, a: NodeId, b: NodeId) -> bool {
    let (NodeKind::Element(x), NodeKind::Element(y)) =
        (document.node_kind(a), document.node_kind(b))
    else {
        return false;
    };
    let attributes = |id| {
        let attributes = document.attributes(id).iter();
        attributes.filter_map(|&attribute| match document.node_kind(attribute) {
            NodeKind::Attribute(attribute) => Some((&attribute.name, &attribute.value)),
            _ => None,
        })
    };
    x.name == y.name && attributes(a).eq(attributes(b))
}

impl TokenSink for Tokens {
    type Handle = NodeId;

    fn process_token(&self, token: Token, line_number: u64) -> TokenSinkResult<NodeId> {
        crate::work::add(1);
        // The rest of a chunk could still clone gigabytes.
        if self.limit_error().is_some() {
            return TokenSinkResult::Continue;
        }
        self.start_token(&token);
        let mut formatting_tag = None;
        if let Token::TagToken(tag) = &token {
            if self.max_attributes.is_some_and(|max| tag.attrs.len() > max) {
                self.exceeded.set(true);
            }
            formatting_tag = is_formatting(&tag.name).then(|| (tag.kind, tag.name.clone()));
        }
        let sink = &self.builder.sink;
        sink.last_formatting_bytes.set(0);
        let result = self.builder.process_token(token, line_number);
        if matches!(formatting_tag, Some((TagKind::StartTag, _))) {
            // The element of the tag itself is made after any clones.
            let own = sink.last_formatting_bytes.get();
            sink.cloned_bytes.set(sink.cloned_bytes.get() - own);
        }
        self.finish_token(formatting_tag);
        result
    }

    fn end(&self) {
        self.builder.end();
    }

    /// The tokenizer asks this at `<![`. If the answer is yes and `CDATA[`
    /// follows, it opens a CDATA section.
    fn adjusted_current_node_present_but_not_in_html_namespace(&self) -> bool {
        self.builder
            .adjusted_current_node_present_but_not_in_html_namespace()
    }
}

/// Builds the tree in the arena. The contents of a template are its children,
/// as Nokogiri builds them.
struct Sink {
    document: RefCell<Document>,
    quirks_mode: Cell<QuirksMode>,
    /// The line of parse errors
    line: Cell<u64>,
    /// The line where the current token starts
    token_line: Cell<u32>,
    in_text_token: Cell<bool>,
    /// The line of the first text that the tree builder holds back in a table.
    /// It inserts that text at the next token.
    pending_text_line: Cell<Option<u32>>,
    /// The formatting elements that the current token made
    formatting_made: RefCell<Vec<NodeId>>,
    errors: RefCell<Vec<ParseError>>,
    max_errors: Option<usize>,
    max_tree_depth: Option<usize>,
    too_deep: Cell<bool>,
    /// Gumbo's size of the formatting elements that no tag of their own made
    cloned_bytes: Cell<usize>,
    /// The size of the last formatting element that the current token made
    last_formatting_bytes: Cell<usize>,
    integration_points: RefCell<HashSet<NodeId>>,
}

impl Sink {
    fn new(options: &Options, max_tree_depth: Option<usize>) -> Sink {
        Sink {
            document: RefCell::new(Document::new(DocumentKind::Html)),
            quirks_mode: Cell::new(QuirksMode::NoQuirks),
            line: Cell::new(1),
            token_line: Cell::new(1),
            in_text_token: Cell::new(false),
            pending_text_line: Cell::new(None),
            formatting_made: RefCell::default(),
            errors: RefCell::new(Vec::new()),
            max_errors: options.max_errors,
            max_tree_depth,
            too_deep: Cell::new(false),
            cloned_bytes: Cell::new(0),
            last_formatting_bytes: Cell::new(0),
            integration_points: RefCell::default(),
        }
    }

    /// Gumbo limits its stack of open elements, which html5ever does
    /// not expose. The depth here is the depth of the element pushed last,
    /// so an element is measured where it is inserted. Void elements are never
    /// pushed. Elements that the adoption agency moves are measured again.
    /// Gumbo does not do that.
    fn check_depth(&self, document: &Document, parent: NodeId, child: NodeId) {
        let Some(max) = self.max_tree_depth else {
            return;
        };
        if self.too_deep.get() {
            return;
        }
        let NodeKind::Element(element) = document.node_kind(child) else {
            return;
        };
        if is_html(&element.name) && VOID_ELEMENTS.contains(&&*element.name.local) {
            return;
        }
        let depth = std::iter::once(parent)
            .chain(document.ancestors(parent))
            .filter(|&id| matches!(document.node_kind(id), NodeKind::Element(_)))
            .take(max)
            .count()
            + 1;
        if depth > max {
            self.too_deep.set(true);
        }
    }

    fn insert(&self, parent: NodeId, before: Option<NodeId>, child: NodeOrText<NodeId>) {
        let mut document = self.document.borrow_mut();
        let node = match child {
            NodeOrText::AppendNode(node) => {
                self.check_depth(&document, parent, node);
                node
            }
            NodeOrText::AppendText(text) => {
                match self.insert_text(&mut document, parent, before, text.as_bytes()) {
                    Some(node) => node,
                    None => return,
                }
            }
        };
        // html5ever asks only for insertions that the DOM allows.
        let _ = match before {
            Some(sibling) => document.insert_before(sibling, node),
            None => document.append_child(parent, node),
        };
    }

    /// Adjacent character tokens make one text node. The characters of a CDATA
    /// section are text too, as in the HTML standard. Gumbo makes one CDATA
    /// node of them and the text around them, and serializes it raw. Returns
    /// a new node to insert, or `None` if the text went into the adjacent node.
    fn insert_text(
        &self,
        document: &mut Document,
        parent: NodeId,
        before: Option<NodeId>,
        text: &[u8],
    ) -> Option<NodeId> {
        crate::work::add(text.len());
        if text.is_empty() {
            return None;
        }
        let line = if self.in_text_token.get() {
            self.pending_text_line.set(None);
            self.token_line.get()
        } else {
            let pending = self.pending_text_line.get();
            pending.unwrap_or(self.token_line.get())
        };
        let neighbour = match before {
            Some(sibling) => document.previous_sibling(sibling),
            None => document.last_child(parent),
        };
        match neighbour.and_then(|id| match document.node_kind(id) {
            NodeKind::Text(_) => document.character_data_mut(id),
            _ => None,
        }) {
            Some(data) => {
                data.extend_from_slice(text);
                None
            }
            None => {
                let node = document.create_text(text.to_vec());
                document.set_line(node, line);
                Some(node)
            }
        }
    }
}

#[derive(Debug)]
struct Name(QualName);

impl ElemName for Name {
    fn ns(&self) -> &Namespace {
        &self.0.ns
    }

    fn local_name(&self) -> &LocalName {
        &self.0.local
    }
}

impl TreeSink for Sink {
    type Handle = NodeId;
    type Output = ();
    type ElemName<'b>
        = Name
    where
        Self: 'b;

    fn finish(self) {}

    fn parse_error(&self, message: Cow<'static, str>) {
        crate::work::add(1);
        let mut errors = self.errors.borrow_mut();
        if self.max_errors.is_none_or(|max| errors.len() < max) {
            errors.push(ParseError {
                line: self.line.get(),
                message: message.into_owned(),
            });
        }
    }

    fn get_document(&self) -> NodeId {
        NodeId::DOCUMENT
    }

    fn elem_name(&self, target: &NodeId) -> Name {
        match self.document.borrow().node_kind(*target) {
            NodeKind::Element(element) => Name(element.name.clone()),
            _ => Name(QualName::new(None, ns!(), local_name!(""))),
        }
    }

    fn create_element(
        &self,
        name: QualName,
        attributes: Vec<Attribute>,
        flags: ElementFlags,
    ) -> NodeId {
        let formatting = name.ns == ns!(html) && is_formatting(&name.local);
        if formatting {
            let bytes = gumbo_bytes(&attributes);
            self.last_formatting_bytes.set(bytes);
            self.cloned_bytes.set(self.cloned_bytes.get() + bytes);
        }
        let mut document = self.document.borrow_mut();
        let element = document.create_element(name);
        document.set_line(element, self.token_line.get());
        if formatting {
            self.formatting_made.borrow_mut().push(element);
        }
        for attribute in attributes {
            let node =
                document.create_attribute(attribute.name, attribute.value.as_bytes().to_vec());
            let _ = document.append_attribute(element, node);
        }
        if flags.mathml_annotation_xml_integration_point {
            self.integration_points.borrow_mut().insert(element);
        }
        element
    }

    fn create_comment(&self, text: StrTendril) -> NodeId {
        let mut document = self.document.borrow_mut();
        let comment = document.create_comment(text.as_bytes().to_vec());
        document.set_line(comment, self.token_line.get());
        comment
    }

    fn create_pi(&self, target: StrTendril, data: StrTendril) -> NodeId {
        self.document
            .borrow_mut()
            .create_processing_instruction(target.as_bytes().to_vec(), data.as_bytes().to_vec())
    }

    fn append(&self, parent: &NodeId, child: NodeOrText<NodeId>) {
        self.insert(*parent, None, child);
    }

    fn append_based_on_parent_node(
        &self,
        element: &NodeId,
        prev_element: &NodeId,
        child: NodeOrText<NodeId>,
    ) {
        let has_parent = self.document.borrow().parent(*element).is_some();
        if has_parent {
            self.append_before_sibling(element, child);
        } else {
            self.append(prev_element, child);
        }
    }

    /// libxml2 makes the doctype the first child of the document, wherever
    /// it was in the input.
    fn append_doctype_to_document(
        &self,
        name: StrTendril,
        public_id: StrTendril,
        system_id: StrTendril,
    ) {
        let optional = |id: StrTendril| (!id.is_empty()).then(|| id.as_bytes().to_vec());
        let mut document = self.document.borrow_mut();
        let doctype = document.create_doctype(Doctype {
            name: name.as_bytes().to_vec(),
            public_id: optional(public_id),
            system_id: optional(system_id),
            internal_subset: None,
        });
        let _ = match document.first_child(NodeId::DOCUMENT) {
            Some(first) => document.insert_before(first, doctype),
            None => document.append_child(NodeId::DOCUMENT, doctype),
        };
    }

    fn get_template_contents(&self, target: &NodeId) -> NodeId {
        *target
    }

    fn same_node(&self, x: &NodeId, y: &NodeId) -> bool {
        crate::work::add(1);
        x == y
    }

    fn set_quirks_mode(&self, mode: html5ever::tree_builder::QuirksMode) {
        self.quirks_mode.set(mode.into());
    }

    fn append_before_sibling(&self, sibling: &NodeId, new_node: NodeOrText<NodeId>) {
        let parent = self.document.borrow().parent(*sibling);
        if let Some(parent) = parent {
            self.insert(parent, Some(*sibling), new_node);
        }
    }

    fn add_attrs_if_missing(&self, target: &NodeId, attributes: Vec<Attribute>) {
        let mut document = self.document.borrow_mut();
        for attribute in attributes {
            let present = document.attributes(*target).iter().any(|&existing| {
                matches!(document.node_kind(existing),
                    NodeKind::Attribute(a) if a.name == attribute.name)
            });
            if !present {
                let node =
                    document.create_attribute(attribute.name, attribute.value.as_bytes().to_vec());
                let _ = document.append_attribute(*target, node);
            }
        }
    }

    fn remove_from_parent(&self, target: &NodeId) {
        self.document.borrow_mut().detach(*target);
    }

    fn reparent_children(&self, node: &NodeId, new_parent: &NodeId) {
        let mut document = self.document.borrow_mut();
        while let Some(child) = document.first_child(*node) {
            if document.append_child(*new_parent, child).is_err() {
                break;
            }
        }
    }

    fn is_mathml_annotation_xml_integration_point(&self, handle: &NodeId) -> bool {
        crate::work::add(1);
        self.integration_points.borrow().contains(handle)
    }

    fn set_current_line(&self, line_number: u64) {
        self.line.set(line_number);
    }
}
