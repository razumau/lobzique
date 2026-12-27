//! Identity constraints: `unique`, `key` and `keyref` (XSD 1.0, part 1, section 3.11).

use super::components::{Components, Name, Symbol, Symbols};
use super::content::find_name;
use super::value::Value;
use crate::dom::{Document, NodeId, NodeKind};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

#[derive(Debug)]
pub(super) struct Constraint {
    pub name: Name,
    pub kind: Kind,
    pub selector: Vec<Path>,
    pub fields: Vec<Vec<Path>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Unique,
    Key,
    /// The index of the key that it refers to
    Reference(usize),
}

const SPACES: [char; 4] = [' ', '\t', '\n', '\r'];

/// The part of XPath that constraints use (3.11.6)
#[derive(Debug, PartialEq)]
pub(super) struct Path {
    is_deep: bool,
    steps: Vec<Test>,
    attribute: Option<Test>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Test {
    Any,
    Namespace(Symbol),
    Name(Name),
}

impl Test {
    fn accepts(self, name: Name) -> bool {
        match self {
            Test::Any => true,
            Test::Namespace(namespace) => namespace == name.namespace,
            Test::Name(wanted) => wanted == name,
        }
    }
}

/// Reads the paths of a selector or, with `is_field`, of a field. `resolve` finds the
/// namespace of a prefix.
pub(super) fn parse(
    text: &str,
    is_field: bool,
    symbols: &mut Symbols,
    resolve: impl Fn(&str) -> Option<String>,
) -> Option<Vec<Path>> {
    text.split('|')
        .map(|path| {
            let path = path.trim_matches(SPACES);
            let deep = path
                .strip_prefix('.')
                .and_then(|rest| rest.trim_start().strip_prefix("//"));
            let mut parts = deep
                .unwrap_or(path)
                .split('/')
                .map(|part| part.trim_matches(SPACES));
            let mut path = Path {
                is_deep: deep.is_some(),
                steps: Vec::new(),
                attribute: None,
            };
            while let Some(part) = parts.next() {
                let attribute = part.strip_prefix('@').or_else(|| axis(part, "attribute"));
                if let Some(test) = attribute {
                    if !is_field || parts.next().is_some() {
                        return None;
                    }
                    path.attribute = Some(name_test(test.trim_start(), symbols, &resolve)?);
                    break;
                }
                if part != "." {
                    let test = axis(part, "child").unwrap_or(part);
                    path.steps.push(name_test(test, symbols, &resolve)?);
                }
            }
            Some(path)
        })
        .collect()
}

fn axis<'a>(step: &'a str, name: &str) -> Option<&'a str> {
    let rest = step.strip_prefix(name)?.trim_start().strip_prefix("::")?;
    Some(rest.trim_start())
}

fn name_test(
    text: &str,
    symbols: &mut Symbols,
    resolve: impl Fn(&str) -> Option<String>,
) -> Option<Test> {
    use super::value::is_nc_name;
    if text == "*" {
        return Some(Test::Any);
    }
    let (namespace, local) = match text.split_once(':') {
        Some((prefix, local)) if is_nc_name(prefix) => (symbols.add(&resolve(prefix)?), local),
        Some(_) => return None,
        None => (Symbol::EMPTY, text),
    };
    if local == "*" {
        return Some(Test::Namespace(namespace));
    }
    is_nc_name(local).then(|| {
        Test::Name(Name {
            namespace,
            local: symbols.add(local),
        })
    })
}

/// What the validation of a document leaves for constraints
#[derive(Default)]
pub(super) struct Values {
    /// Elements and attributes that were validated. None has no simple value.
    pub nodes: HashMap<NodeId, Option<Value>>,
    /// Attributes that an element doesn't have but the schema gives it
    pub defaults: HashMap<NodeId, Vec<(Name, Value)>>,
    pub nilled: HashSet<NodeId>,
    /// The keys found so far, each with its constraint, in the order that elements ended
    tables: Vec<(usize, Table)>,
}

type Table = HashMap<Vec<Value>, NodeId>;

/// The keys that references in an element can refer to: its own, and those of the
/// elements below it, unless different ones have the same key (3.11.5).
struct Keys<'a> {
    own: Option<&'a Table>,
    /// None for a key of different elements
    below: HashMap<&'a [Value], Option<NodeId>>,
}

impl<'a> Keys<'a> {
    fn new(tables: &'a [(usize, Table)], key: usize, has_own: bool) -> Keys<'a> {
        let mut found = tables
            .iter()
            .rev()
            .filter(|(index, _)| *index == key)
            .map(|(_, table)| table);
        let own = if has_own { found.next() } else { None };
        let mut below: HashMap<&[Value], Option<NodeId>> = HashMap::new();
        for (sequence, &node) in found.flatten() {
            crate::work::add(1);
            below
                .entry(&**sequence)
                .and_modify(|other| *other = other.filter(|&other| other == node))
                .or_insert(Some(node));
        }
        Keys { own, below }
    }

    fn contains(&self, sequence: &[Value]) -> bool {
        crate::work::add(1);
        self.own.is_some_and(|own| own.contains_key(sequence))
            || self.below.get(sequence).is_some_and(Option::is_some)
    }
}

pub(super) struct Problem {
    pub node: NodeId,
    pub message: String,
}

impl Values {
    pub fn table_count(&self) -> usize {
        self.tables.len()
    }

    /// Checks the constraints of an element when it ends. `first_table` is how many
    /// tables there were when it started.
    pub fn check(
        &mut self,
        components: &Components,
        document: &Document,
        element: NodeId,
        constraints: &[usize],
        first_table: usize,
    ) -> Vec<Problem> {
        let mut problems = Vec::new();
        let is_reference =
            |index: &&usize| matches!(components.constraints[**index].kind, Kind::Reference(_));
        let (references, keys): (Vec<_>, Vec<_>) = constraints.iter().partition(is_reference);
        for &index in &keys {
            let constraint = &components.constraints[index];
            let mut table = HashMap::new();
            for (node, sequence) in
                self.sequences(components, document, element, constraint, &mut problems)
            {
                let Entry::Vacant(entry) = table.entry(sequence) else {
                    let kind = match constraint.kind {
                        Kind::Key => "key",
                        _ => "unique",
                    };
                    problems.push(Problem {
                        node,
                        message: format!(
                            "Duplicate key-sequence {} in {kind} identity-constraint '{}'.",
                            self.describe(components, document, node, constraint),
                            components.symbols.describe(constraint.name),
                        ),
                    });
                    continue;
                };
                entry.insert(node);
            }
            self.tables.push((index, table));
        }
        for &index in &references {
            let constraint = &components.constraints[index];
            let Kind::Reference(key) = constraint.kind else {
                continue;
            };
            let found = Keys::new(&self.tables[first_table..], key, keys.contains(&key));
            let sequences =
                self.sequences(components, document, element, constraint, &mut problems);
            for (node, sequence) in sequences {
                if !found.contains(&sequence) {
                    problems.push(Problem {
                        node,
                        message: format!(
                            "No match found for key-sequence {} of keyref '{}'.",
                            self.describe(components, document, node, constraint),
                            components.symbols.describe(constraint.name),
                        ),
                    });
                }
            }
        }
        problems
    }

    /// The selected elements that have all fields, with the values of these
    fn sequences(
        &self,
        components: &Components,
        document: &Document,
        element: NodeId,
        constraint: &Constraint,
        problems: &mut Vec<Problem>,
    ) -> Vec<(NodeId, Vec<Value>)> {
        let mut found = Vec::new();
        for target in self.select(components, document, element, &constraint.selector) {
            let mut sequence = Vec::new();
            let mut problem = None;
            for field in &constraint.fields {
                match self.field(components, document, target, field) {
                    Ok(Some(value)) => sequence.push(value.clone()),
                    Ok(None) if constraint.kind == Kind::Key => {
                        problem = Some(
                            "Not all fields of key identity-constraint '{}' evaluate to a node.",
                        );
                    }
                    Ok(None) => {}
                    Err(message) => problem = Some(message),
                }
            }
            match problem {
                Some(message) => problems.push(Problem {
                    node: target,
                    message: message.replace("{}", &components.symbols.describe(constraint.name)),
                }),
                None if sequence.len() == constraint.fields.len() => found.push((target, sequence)),
                None => {}
            }
        }
        found
    }

    fn field(
        &self,
        components: &Components,
        document: &Document,
        target: NodeId,
        paths: &[Path],
    ) -> Result<Option<&Value>, &'static str> {
        let mut nodes = HashSet::new();
        let mut value = None;
        for path in paths {
            for element in self.select(components, document, target, std::slice::from_ref(path)) {
                let found = match path.attribute {
                    None => vec![(element, self.nodes[&element].as_ref())],
                    Some(test) => self.attributes(components, document, element, test),
                };
                for (node, found) in found {
                    if nodes.insert(node) {
                        value = Some((node, found));
                    }
                }
            }
        }
        match value {
            None => Ok(None),
            Some(_) if nodes.len() > 1 => {
                Err("A field of identity-constraint '{}' evaluates to more than one node.")
            }
            Some((node, _)) if self.nilled.contains(&node) => Ok(None),
            Some((_, None)) => Err(
                "A field of identity-constraint '{}' evaluates to a node without a simple value.",
            ),
            Some((_, value)) => Ok(value),
        }
    }

    fn attributes(
        &self,
        components: &Components,
        document: &Document,
        element: NodeId,
        test: Test,
    ) -> Vec<(NodeId, Option<&Value>)> {
        let mut found = Vec::new();
        for &id in document.attributes(element) {
            let NodeKind::Attribute(attribute) = document.node_kind(id) else {
                continue;
            };
            let name = find_name(components, &attribute.name.ns, &attribute.name.local);
            if let Some(value) = self.nodes.get(&id).filter(|_| test.accepts(name)) {
                found.push((id, value.as_ref()));
            }
        }
        let defaults = self.defaults.get(&element).into_iter().flatten();
        for (_, value) in defaults.filter(|(name, _)| test.accepts(*name)) {
            found.push((element, Some(value)));
        }
        found
    }

    /// The validated elements that the paths lead to, each once
    fn select(
        &self,
        components: &Components,
        document: &Document,
        from: NodeId,
        paths: &[Path],
    ) -> Vec<NodeId> {
        let mut found = Vec::new();
        for path in paths {
            let mut current = vec![from];
            if path.is_deep {
                let deep = document.descendants(from);
                current.extend(deep.filter(|node| self.nodes.contains_key(node)));
            }
            for test in &path.steps {
                let children = current
                    .iter()
                    .flat_map(|&node| document.element_children(node));
                current = children
                    .filter(|&child| self.nodes.contains_key(&child))
                    .filter(|&child| {
                        let namespace = document.namespace(child).map_or("", |ns| ns.href);
                        let name = document.node_name(child).unwrap_or_default();
                        let name = std::str::from_utf8(name).unwrap_or_default();
                        test.accepts(find_name(components, namespace, name))
                    })
                    .collect();
            }
            found.extend(current);
        }
        if paths.len() > 1 {
            let mut seen = HashSet::new();
            found.retain(|&node| seen.insert(node));
        }
        found
    }

    /// The fields as the document has them
    fn describe(
        &self,
        components: &Components,
        document: &Document,
        target: NodeId,
        constraint: &Constraint,
    ) -> String {
        let fields = constraint.fields.iter().map(|field| {
            let text = field.iter().find_map(|path| {
                let element = *self
                    .select(components, document, target, std::slice::from_ref(path))
                    .first()?;
                match path.attribute {
                    None => document.content(element),
                    Some(test) => {
                        let (id, _) = *self
                            .attributes(components, document, element, test)
                            .first()?;
                        match document.node_kind(id) {
                            NodeKind::Attribute(attribute) => Some(attribute.value.clone()),
                            _ => None,
                        }
                    }
                }
            });
            let text = text.unwrap_or_default();
            format!("'{}'", super::shown(&String::from_utf8_lossy(&text)))
        });
        format!("[{}]", fields.collect::<Vec<_>>().join(", "))
    }
}
