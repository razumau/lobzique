//! libxml2's HTML serializer (HTMLtree.c 2.13, as patched by Nokogiri),
//! for `to_html` in XML documents. HTML documents use the HTML5 one.

use super::html_entities::ENTITIES;
use super::save_options::FORMAT;
use super::serialize::{decode_utf8, is_boolean_attribute, Output, Saver};
use crate::dom::{c_string, Doctype, Document, NodeId, NodeKind};

/// `htmlNodeDumpOutputInternal`, or `htmlDocContentDumpFormatOutput` with
/// `as_html_document`, which escapes text as in an HTML document.
pub(super) fn write(
    document: &Document,
    id: NodeId,
    encoding: Option<&[u8]>,
    options: u32,
    as_html_document: bool,
) -> Output {
    let known_encoding = encoding.or(document.encoding());
    let mut writer = HtmlWriter {
        // xmlNsListDumpOutput passes no document, so no encoding.
        saver: Saver::new(document, None, b"", options, false),
        document,
        format: options & FORMAT != 0,
        escapes_non_ascii: known_encoding.is_none() && !as_html_document,
        as_html_document,
        meta: known_encoding.and_then(|encoding| Meta::declaring(document, encoding)),
        has_new_meta: None,
    };
    writer.node(id);
    let bytes = writer.saver.out;
    match known_encoding
        .map(<[u8]>::to_vec)
        .or_else(|| declared_encoding(document))
    {
        Some(encoding) => Output {
            bytes,
            encoding: Some(encoding),
        },
        None => Output {
            bytes: with_entities(&bytes),
            encoding: None,
        },
    }
}

struct HtmlWriter<'a> {
    saver: Saver<'a>,
    document: &'a Document,
    format: bool,
    escapes_non_ascii: bool,
    as_html_document: bool,
    meta: Option<Meta>,
    /// The element that was given a `meta`.
    has_new_meta: Option<NodeId>,
}

/// What `htmlSetMetaEncoding` does to the tree, done to the output only.
struct Meta {
    place: MetaPlace,
    content: Vec<u8>,
}

#[derive(PartialEq, Eq)]
enum MetaPlace {
    FirstChildOf(NodeId),
    Existing(NodeId),
}

impl Meta {
    fn declaring(document: &Document, encoding: &[u8]) -> Option<Meta> {
        let (parent, first) = meta_candidates(document, |a, b| a.eq_ignore_ascii_case(b))?;
        let place = match content_type(document, first, |a, b| a.eq_ignore_ascii_case(b)) {
            Some((_, content)) if contains_ignoring_case(content, encoding) => return None,
            Some((meta, _)) => MetaPlace::Existing(meta),
            None => MetaPlace::FirstChildOf(parent?),
        };
        let mut content = b"text/html; charset=".to_vec();
        content.extend_from_slice(encoding);
        // The size of its buffer
        content.truncate(99);
        Some(Meta { place, content })
    }
}

type SameName = fn(&str, &str) -> bool;

/// Where to look for a `meta`: the first node to look at, with its siblings, and
/// the element they are in.
fn meta_candidates(
    document: &Document,
    same: SameName,
) -> Option<(Option<NodeId>, Option<NodeId>)> {
    let find = |parent: NodeId, names: &[&str]| {
        document.children(parent).find_map(|child| {
            let name = element_name(document, child)?;
            let index = names.iter().position(|wanted| same(name, wanted))?;
            Some((child, index))
        })
    };
    let in_head = |head| Some((Some(head), document.first_child(head)));
    match find(NodeId::DOCUMENT, &["html", "head", "meta"])? {
        (html, 0) => match find(html, &["head", "meta"])? {
            (head, 0) => in_head(head),
            (meta, _) => Some((Some(html), Some(meta))),
        },
        (head, 1) => in_head(head),
        (meta, _) => Some((None, Some(meta))),
    }
}

/// The first `meta` with a Content-Type, and its `content`.
fn content_type(
    document: &Document,
    first: Option<NodeId>,
    same: SameName,
) -> Option<(NodeId, &[u8])> {
    std::iter::successors(first, |&id| document.next_sibling(id))
        .filter(|&id| element_name(document, id).is_some_and(|name| same(name, "meta")))
        .find_map(|meta| {
            let mut is_content_type = false;
            let mut content = None;
            for &attribute in document.attributes(meta) {
                let NodeKind::Attribute(attribute) = document.node_kind(attribute) else {
                    continue;
                };
                let name = &*attribute.name.local;
                let value = c_string(&attribute.value);
                if name.eq_ignore_ascii_case("http-equiv")
                    && value.eq_ignore_ascii_case(b"Content-Type")
                {
                    is_content_type = true;
                } else if name.eq_ignore_ascii_case("content") {
                    content = Some(value);
                }
                if let (true, Some(content)) = (is_content_type, content) {
                    return Some((meta, content));
                }
            }
            None
        })
}

/// `htmlGetMetaEncoding`
fn declared_encoding(document: &Document) -> Option<Vec<u8>> {
    let (_, first) = meta_candidates(document, |a, b| a == b)?;
    let (_, content) = content_type(document, first, |a, b| a == b)?;
    let label = [
        "charset=",
        "Charset=",
        "CHARSET=",
        "charset =",
        "Charset =",
        "CHARSET =",
    ]
    .iter()
    .find_map(|key| {
        let start = content
            .windows(key.len())
            .position(|window| window == key.as_bytes())?;
        Some(&content[start + key.len()..])
    })?;
    let start = label.iter().position(|byte| !b" \t".contains(byte));
    Some(label[start.unwrap_or(label.len())..].to_vec())
}

fn contains_ignoring_case(text: &[u8], wanted: &[u8]) -> bool {
    wanted.is_empty()
        || text
            .windows(wanted.len())
            .any(|window| window.eq_ignore_ascii_case(wanted))
}

fn element_name(document: &Document, id: NodeId) -> Option<&str> {
    match document.node_kind(id) {
        NodeKind::Element(element) => Some(&element.name.local),
        _ => None,
    }
}

impl HtmlWriter<'_> {
    fn put(&mut self, bytes: &[u8]) {
        self.saver.out.extend_from_slice(bytes);
    }

    /// `htmlNodeDumpFormatOutput`
    fn node(&mut self, root: NodeId) {
        let document = self.document;
        let mut current = root;
        loop {
            if self.open(current) {
                current = document
                    .first_child(current)
                    .expect("descending into children");
                continue;
            }
            while current != root {
                if let Some(next) = document.next_sibling(current) {
                    current = next;
                    break;
                }
                current = document
                    .parent(current)
                    .expect("a node below the root has a parent");
                self.close(current);
            }
            if current == root {
                return;
            }
        }
    }

    /// Writes a node up to its children. Returns whether they come next.
    fn open(&mut self, id: NodeId) -> bool {
        let document = self.document;
        match document.node_kind(id) {
            NodeKind::Document => {
                if let Some(doctype) = document.doctype() {
                    if let NodeKind::Doctype(doctype) = document.node_kind(doctype) {
                        self.doctype(doctype);
                    }
                }
                if document.first_child(id).is_some() {
                    return true;
                }
                self.put(b"\n");
            }
            NodeKind::Element(_) => return self.start_tag(id),
            NodeKind::Attribute(_) => self.attribute(id),
            NodeKind::Text(text) => {
                let is_raw = document
                    .parent(id)
                    .and_then(|parent| element_name(document, parent))
                    .is_some_and(|name| {
                        name.eq_ignore_ascii_case("script") || name.eq_ignore_ascii_case("style")
                    });
                if is_raw {
                    self.put(c_string(text));
                } else {
                    let text = self.escaped(c_string(text));
                    self.put(&text);
                }
            }
            NodeKind::CData(text) => self.put(c_string(text)),
            NodeKind::EntityReference(name) => self.saver.entity_reference(name),
            NodeKind::Comment(text) => {
                self.put(b"<!--");
                self.put(c_string(text));
                self.put(b"-->");
            }
            NodeKind::ProcessingInstruction(instruction) => {
                self.put(b"<?");
                self.put(c_string(&instruction.target));
                if !instruction.data.is_empty() {
                    self.put(b" ");
                    self.put(c_string(&instruction.data));
                }
                self.put(b">");
            }
            NodeKind::Doctype(_) | NodeKind::DocumentFragment => {}
        }
        false
    }

    fn start_tag(&mut self, id: NodeId) -> bool {
        let document = self.document;
        let NodeKind::Element(element) = document.node_kind(id) else {
            unreachable!("called for elements");
        };
        let name = &*element.name.local;
        let namespace = document.namespace(id);
        let prefix = namespace.as_ref().and_then(|ns| ns.prefix);
        let is_html = namespace.is_none();
        self.put(b"<");
        self.saver.qualified_name(prefix, name);
        for definition in element.namespace_definitions.iter() {
            self.saver
                .namespace_definition(definition.prefix.as_deref(), &definition.href);
        }
        let new_content = self
            .meta
            .take_if(|meta| meta.place == MetaPlace::Existing(id))
            .map(|meta| meta.content);
        let mut content_is_written = new_content.is_none();
        for &attribute in &element.attributes {
            if !content_is_written && self.is_content_attribute(attribute) {
                self.attribute_with_value(attribute, new_content.as_deref().unwrap_or_default());
                content_is_written = true;
            } else {
                self.attribute(attribute);
            }
        }
        if let (false, Some(content)) = (content_is_written, &new_content) {
            self.put(b" content=");
            self.quoted_escaped(content);
        }
        self.put(b">");
        if is_html && is_empty(name) {
            self.newline_after(id);
            return false;
        }

        let has_children = document.first_child(id).is_some();
        let new_meta = self
            .meta
            .take_if(|meta| meta.place == MetaPlace::FirstChildOf(id));
        if let Some(meta) = new_meta {
            self.has_new_meta = Some(id);
            let formats = self.format && has_children;
            if formats && self.is_formatted(id) {
                self.put(b"\n");
            }
            self.put(b"<meta http-equiv=\"Content-Type\" content=");
            self.quoted_escaped(&meta.content);
            self.put(b">");
            let first = document.first_child(id);
            if formats && !first.is_some_and(|first| self.is_text(first)) && !name.starts_with('p')
            {
                self.put(b"\n");
            }
            if has_children {
                return true;
            }
            self.saver.end_tag(prefix, name);
        } else if has_children {
            if self.format
                && self.is_formatted(id)
                && self.has_many_children(id)
                && !document
                    .first_child(id)
                    .is_some_and(|first| self.is_text(first))
            {
                self.put(b"\n");
            }
            return true;
        } else if !(is_html && name.eq_ignore_ascii_case("li")) {
            // Of the elements in htmlElemDesc with saveEndTag, only li is not
            // empty.
            self.saver.end_tag(prefix, name);
        }
        self.newline_after(id);
        false
    }

    /// Writes what follows the children of a node.
    fn close(&mut self, id: NodeId) {
        let document = self.document;
        let Some(name) = element_name(document, id) else {
            if matches!(document.node_kind(id), NodeKind::Document) {
                self.put(b"\n");
            }
            return;
        };
        if self.format
            && self.is_formatted(id)
            && self.has_many_children(id)
            && !document
                .last_child(id)
                .is_some_and(|last| self.is_text(last))
        {
            self.put(b"\n");
        }
        let prefix = document.namespace(id).and_then(|ns| ns.prefix);
        self.saver.end_tag(prefix, name);
        self.newline_after(id);
    }

    fn newline_after(&mut self, id: NodeId) {
        let document = self.document;
        let parent_allows = document
            .parent(id)
            .and_then(|parent| element_name(document, parent))
            .is_some_and(|name| !name.starts_with('p'));
        let next_allows = document
            .next_sibling(id)
            .is_some_and(|next| !self.is_text(next));
        if self.format && self.is_block(id) && next_allows && parent_allows {
            self.put(b"\n");
        }
    }

    fn is_block(&self, id: NodeId) -> bool {
        self.document.namespace(id).is_none()
            && element_name(self.document, id).is_some_and(is_block)
    }

    /// Its content is on lines of its own. p, pre and param are not.
    fn is_formatted(&self, id: NodeId) -> bool {
        self.is_block(id)
            && element_name(self.document, id).is_some_and(|name| !name.starts_with('p'))
    }

    fn is_text(&self, id: NodeId) -> bool {
        matches!(
            self.document.node_kind(id),
            NodeKind::Text(_) | NodeKind::EntityReference(_)
        )
    }

    fn has_many_children(&self, id: NodeId) -> bool {
        self.has_new_meta == Some(id)
            || self.document.first_child(id) != self.document.last_child(id)
    }

    fn doctype(&mut self, doctype: &Doctype) {
        self.put(b"<!DOCTYPE ");
        self.put(c_string(&doctype.name));
        let system_id = doctype.system_id.as_deref().map(c_string);
        if let Some(public_id) = &doctype.public_id {
            self.put(b" PUBLIC ");
            self.saver.quoted(public_id);
            if let Some(system_id) = system_id {
                self.put(b" ");
                self.saver.quoted(system_id);
            }
        } else if let Some(system_id) = system_id.filter(|&id| id != b"about:legacy-compat") {
            self.put(b" SYSTEM ");
            self.saver.quoted(system_id);
        }
        self.put(b">\n");
    }

    fn is_content_attribute(&self, id: NodeId) -> bool {
        matches!(self.document.node_kind(id), NodeKind::Attribute(a) if &*a.name.local == "content")
            && self.document.namespace(id).is_none()
    }

    fn attribute(&mut self, id: NodeId) {
        if let NodeKind::Attribute(attribute) = self.document.node_kind(id) {
            self.attribute_with_value(id, &attribute.value);
        }
    }

    /// `htmlAttrDumpOutput`
    fn attribute_with_value(&mut self, id: NodeId, value: &[u8]) {
        let document = self.document;
        let NodeKind::Attribute(attribute) = document.node_kind(id) else {
            return;
        };
        let name = &*attribute.name.local;
        let namespace = document.namespace(id);
        self.put(b" ");
        self.saver
            .qualified_name(namespace.as_ref().and_then(|ns| ns.prefix), name);
        if is_boolean_attribute(name) {
            return;
        }
        self.put(b"=");
        let element = document
            .parent(id)
            .filter(|&element| document.namespace(element).is_none())
            .and_then(|element| element_name(document, element));
        let is_uri = namespace.is_none()
            && element.is_some_and(|element| {
                ["href", "action", "src"]
                    .iter()
                    .any(|uri| name.eq_ignore_ascii_case(uri))
                    || (name.eq_ignore_ascii_case("name") && element.eq_ignore_ascii_case("a"))
            });
        if is_uri {
            let value = escape_uri(&self.escaped(c_string(value)));
            self.saver.quoted(&value);
        } else {
            self.quoted_escaped(c_string(value));
        }
    }

    fn quoted_escaped(&mut self, value: &[u8]) {
        let value = self.escaped(value);
        self.saver.quoted(&value);
    }

    /// `xmlEncodeEntitiesInternal`
    fn escaped(&self, text: &[u8]) -> Vec<u8> {
        crate::work::add(text.len());
        let mut out = Vec::with_capacity(text.len());
        let mut index = 0;
        while index < text.len() {
            let byte = text[index];
            match byte {
                b'<' => out.extend_from_slice(b"&lt;"),
                b'>' => out.extend_from_slice(b"&gt;"),
                b'&' => out.extend_from_slice(b"&amp;"),
                b'\r' if !self.as_html_document => out.extend_from_slice(b"&#13;"),
                b'\n' | b'\t' | b'\r' | 0x20..0x80 => out.push(byte),
                0x80.. if self.escapes_non_ascii => {
                    let (character, length) = decode_utf8(&text[index..]);
                    out.extend_from_slice(format!("&#x{character:X};").as_bytes());
                    index += length;
                    continue;
                }
                0x80.. => out.push(byte),
                // Control characters are left out.
                _ => {}
            }
            index += 1;
        }
        out
    }
}

/// `xmlURIEscapeStr` with the exceptions that `htmlAttrDumpOutput` gives it
fn escape_uri(value: &[u8]) -> Vec<u8> {
    let start = value
        .iter()
        .position(|byte| !b" \t\n\r".contains(byte))
        .unwrap_or(value.len());
    let mut out = Vec::with_capacity(value.len());
    for &byte in &value[start..] {
        // Everything printable in ASCII is unreserved or an exception.
        if byte.is_ascii_graphic() {
            out.push(byte);
        } else {
            out.extend_from_slice(format!("%{byte:02X}").as_bytes());
        }
    }
    out
}

/// The output encoder called HTML, `UTF8ToHtml`: ASCII, with everything else as
/// entities.
fn with_entities(bytes: &[u8]) -> Vec<u8> {
    if bytes.is_ascii() {
        return bytes.to_vec();
    }
    let mut out = String::with_capacity(bytes.len());
    for character in String::from_utf8_lossy(bytes).chars() {
        if character.is_ascii() {
            out.push(character);
            continue;
        }
        let code = u32::from(character);
        out.push('&');
        match ENTITIES.binary_search_by_key(&code, |&(code, _)| code) {
            Ok(index) => out.push_str(ENTITIES[index].1),
            Err(_) => {
                out.push('#');
                out.push_str(&code.to_string());
            }
        }
        out.push(';');
    }
    out.into_bytes()
}

/// `empty` in `html40ElementTable`
fn is_empty(name: &str) -> bool {
    listed(
        name,
        &[
            "area", "base", "basefont", "br", "col", "frame", "hr", "img", "input", "isindex",
            "link", "meta", "param",
        ],
    )
}

/// Not `isinline` in `html40ElementTable`
fn is_block(name: &str) -> bool {
    listed(
        name,
        &[
            "address",
            "area",
            "base",
            "blockquote",
            "body",
            "caption",
            "center",
            "col",
            "colgroup",
            "dd",
            "dir",
            "div",
            "dl",
            "dt",
            "fieldset",
            "form",
            "frame",
            "frameset",
            "h1",
            "h2",
            "h3",
            "h4",
            "h5",
            "h6",
            "head",
            "hr",
            "html",
            "isindex",
            "legend",
            "li",
            "link",
            "menu",
            "meta",
            "noframes",
            "noscript",
            "ol",
            "optgroup",
            "option",
            "p",
            "param",
            "pre",
            "style",
            "table",
            "tbody",
            "td",
            "tfoot",
            "th",
            "thead",
            "title",
            "tr",
            "ul",
        ],
    )
}

fn listed(name: &str, names: &[&str]) -> bool {
    names.iter().any(|listed| listed.eq_ignore_ascii_case(name))
}
