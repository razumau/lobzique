//! Fills `<selectedcontent>` as the HTML standard does. The standard updates it
//! while it parses. This does it once after the parse, which gives the same tree
//! for valid markup and copies an option only once for each `<selectedcontent>`.

use super::{is_void, LimitError};
use crate::dom::{Document, NodeId, NodeKind, QualName};
use html5ever::{local_name, ns, LocalName};

/// `sizeof(GumboNode)` and `sizeof(GumboAttribute)` on 64-bit platforms, so that
/// the limit on clones is where Nokogiri has it
pub(super) const GUMBO_NODE_BYTES: usize = 160;
pub(super) const GUMBO_ATTRIBUTE_BYTES: usize = 152;

pub(super) struct Limits {
    pub max_tree_depth: Option<usize>,
    pub max_cloned_bytes: Option<usize>,
    /// What the clones of formatting elements took
    pub cloned_bytes: usize,
}

pub(super) fn fill(document: &mut Document, limits: Limits) -> Result<(), LimitError> {
    let Some(root) = document.element_children(NodeId::DOCUMENT).next() else {
        return Ok(());
    };
    let mut cloned_bytes = limits.cloned_bytes;
    for select in find_selects(document) {
        if select.contents.is_empty() {
            continue;
        }
        let Some(sources) = select.sources(document) else {
            continue;
        };
        let size = Size::of(document, &sources);
        for &(target, depth) in &select.contents {
            cloned_bytes = cloned_bytes.saturating_add(size.bytes);
            if limits
                .max_cloned_bytes
                .is_some_and(|max| cloned_bytes > max)
            {
                return Err(LimitError::TooManyClones);
            }
            if size.depth > 0
                && limits
                    .max_tree_depth
                    .is_some_and(|max| depth + size.depth > max)
            {
                return Err(LimitError::TreeTooDeep);
            }
            while let Some(child) = document.first_child(target) {
                document.detach(child);
            }
            for &source in &sources {
                document.append_copy(source, target, root, is_excluded);
            }
        }
    }
    Ok(())
}

struct Select {
    id: NodeId,
    options: Vec<SelectOption>,
    /// Each `<selectedcontent>` to fill, with its depth in elements
    contents: Vec<(NodeId, usize)>,
}

struct SelectOption {
    id: NodeId,
    disabled: bool,
}

impl Select {
    /// The nodes that go into each `<selectedcontent>`. `None` leaves it as it is.
    fn sources(&self, document: &Document) -> Option<Vec<NodeId>> {
        if has_attribute(document, self.id, b"multiple") {
            return Some(self.options.iter().map(|option| option.id).collect());
        }
        let selected = self
            .options
            .iter()
            .rfind(|option| has_attribute(document, option.id, b"selected"));
        let option = selected.or_else(|| {
            let first_enabled = self.options.iter().find(|option| !option.disabled);
            first_enabled.filter(|_| self.shows_one_option(document))
        })?;
        let children = document.children(option.id);
        let copied = children.filter(|&child| !is_excluded(document, child));
        Some(copied.collect())
    }

    /// Whether the display size of a select without `multiple` is 1
    fn shows_one_option(&self, document: &Document) -> bool {
        let Some(size) = document.attribute_value(self.id, b"size") else {
            return true;
        };
        let size = size.trim_ascii_start();
        let size = size.strip_prefix(b"+").unwrap_or(size);
        let end = size.iter().position(|byte| !byte.is_ascii_digit());
        let digits = &size[..end.unwrap_or(size.len())];
        let significant = digits.iter().position(|&digit| digit != b'0');
        digits.is_empty() || significant.is_some_and(|start| &digits[start..] == b"1")
    }
}

/// What the ancestors of a node decide about it
#[derive(Clone, Copy, Default)]
struct Scope {
    /// How many elements contain the node
    depth: usize,
    /// The index of the outermost select. Nothing in a nested select is filled.
    select: Option<usize>,
    in_option_or_content: bool,
    /// Options here are not in the select's list of options.
    unlisted: bool,
    optgroup: Option<Optgroup>,
}

#[derive(Clone, Copy)]
struct Optgroup {
    disabled: bool,
}

fn find_selects(document: &Document) -> Vec<Select> {
    let mut selects: Vec<Select> = Vec::new();
    let mut scopes = vec![Scope::default()];
    walk(document, NodeId::DOCUMENT, |node, level| {
        scopes.truncate(level);
        let outer = scopes[level - 1];
        let mut scope = outer;
        if let NodeKind::Element(element) = document.node_kind(node) {
            scope.depth += 1;
            match html_name(&element.name) {
                // Its contents are a tree of their own in the standard.
                Some(&local_name!("template")) => {
                    scope = Scope {
                        depth: scope.depth,
                        ..Scope::default()
                    };
                }
                Some(&local_name!("select")) if outer.select.is_some() => {
                    scope.in_option_or_content = true;
                    scope.unlisted = true;
                }
                Some(&local_name!("select")) => {
                    scope.select = Some(selects.len());
                    scope.unlisted = false;
                    scope.optgroup = None;
                    selects.push(Select {
                        id: node,
                        options: Vec::new(),
                        contents: Vec::new(),
                    });
                }
                Some(&local_name!("datalist")) => scope.unlisted = true,
                Some(&local_name!("optgroup")) => {
                    scope.unlisted |= outer.optgroup.is_some();
                    scope.optgroup = Some(Optgroup {
                        disabled: has_attribute(document, node, b"disabled"),
                    });
                }
                Some(&local_name!("option")) => {
                    if let Some(select) = outer.select.filter(|_| !outer.unlisted) {
                        selects[select].options.push(SelectOption {
                            id: node,
                            disabled: has_attribute(document, node, b"disabled")
                                || outer.optgroup.is_some_and(|optgroup| optgroup.disabled),
                        });
                    }
                    scope.in_option_or_content = true;
                    scope.unlisted = true;
                }
                Some(name) if &**name == "selectedcontent" => {
                    if let Some(select) = outer.select.filter(|_| !outer.in_option_or_content) {
                        selects[select].contents.push((node, scope.depth));
                    }
                    scope.in_option_or_content = true;
                    scope.unlisted = true;
                }
                _ => {}
            }
        }
        scopes.push(scope);
        true
    });
    selects
}

/// What a copy of some nodes takes of the limits
#[derive(Default)]
struct Size {
    bytes: usize,
    /// In elements, without void elements, as the parser counts
    depth: usize,
}

impl Size {
    fn of(document: &Document, nodes: &[NodeId]) -> Size {
        let mut size = Size::default();
        for &node in nodes {
            size.add(document, node, 1);
            walk(document, node, |descendant, level| {
                let included = !is_excluded(document, descendant);
                if included {
                    size.add(document, descendant, level + 1);
                }
                included
            });
        }
        size
    }

    fn add(&mut self, document: &Document, node: NodeId, depth: usize) {
        self.bytes += GUMBO_NODE_BYTES;
        match document.node_kind(node) {
            NodeKind::Element(element) => {
                for &attribute in &element.attributes {
                    if let NodeKind::Attribute(attribute) = document.node_kind(attribute) {
                        let text = attribute.name.local.len() + 1 + attribute.value.len() + 1;
                        self.bytes += GUMBO_ATTRIBUTE_BYTES + text;
                    }
                }
                if !is_void(&element.name) {
                    self.depth = self.depth.max(depth);
                }
            }
            NodeKind::Text(text) | NodeKind::Comment(text) => self.bytes += text.len(),
            _ => {}
        }
    }
}

/// Visits the descendants of `root` in document order, each with its level below
/// `root`. The children of a node are left out if `visit` returns false.
fn walk(document: &Document, root: NodeId, mut visit: impl FnMut(NodeId, usize) -> bool) {
    let mut level = 1;
    let mut next = document.first_child(root);
    while let Some(node) = next {
        crate::work::add(1);
        if visit(node, level) {
            if let Some(child) = document.first_child(node) {
                level += 1;
                next = Some(child);
                continue;
            }
        }
        let mut finished = node;
        next = loop {
            if let Some(sibling) = document.next_sibling(finished) {
                break Some(sibling);
            }
            match document.parent(finished) {
                Some(parent) if parent != root => finished = parent,
                _ => break None,
            }
            level -= 1;
        };
    }
}

/// The standard's "is excluded from a selectedcontent"
fn is_excluded(document: &Document, node: NodeId) -> bool {
    let NodeKind::Element(element) = document.node_kind(node) else {
        return false;
    };
    let name = &element.name;
    match html_name(name) {
        Some(local) => matches!(
            *local,
            local_name!("script")
                | local_name!("frame")
                | local_name!("iframe")
                | local_name!("embed")
                | local_name!("object")
        ),
        None => name.ns == ns!(svg) && name.local == local_name!("script"),
    }
}

fn html_name(name: &QualName) -> Option<&LocalName> {
    (name.ns == ns!(html)).then_some(&name.local)
}

fn has_attribute(document: &Document, element: NodeId, name: &[u8]) -> bool {
    document.attribute_value(element, name).is_some()
}
