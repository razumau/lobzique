//! The documents of a schema: the main one, and the local files that it includes and
//! imports. Nothing is loaded from the network.

use super::components::XSD;
use super::SchemaError;
use crate::dom::{Document, NodeId, NodeKind};
use crate::xml::{
    detect_encoding, parse_document, save_options, serialize, Encoding, Input, ParseOptions,
};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

/// How deep documents can include others
const MAX_DEPTH: usize = 100;

const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";
const XLINK_NAMESPACE: &str = "http://www.w3.org/1999/xlink";

/// Schemas import these by the URLs of the W3C, whose schemas they are, without the
/// documentation.
const BUILT_IN: [(&str, &str); 2] = [
    (XML_NAMESPACE, include_str!("xml.xsd")),
    (XLINK_NAMESPACE, include_str!("xlink.xsd")),
];

/// Where the documents that a schema refers to are
pub trait SchemaFiles {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>>;
    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf>;
}

pub(super) struct Disk;

impl SchemaFiles for Disk {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        std::fs::read(path)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        std::fs::canonicalize(path)
    }
}

pub(super) struct Source {
    pub document: Document,
    pub file: Option<String>,
    pub root: NodeId,
    /// The namespace of its definitions. Empty for none.
    pub target: String,
    /// It has no target namespace itself, and takes that of the document that includes it.
    pub is_chameleon: bool,
    /// The namespaces that it imports
    pub imports: Vec<String>,
}

pub(super) struct Sources<'a> {
    files: &'a dyn SchemaFiles,
    /// A document comes after those that it includes, so that it can redefine them.
    pub list: Vec<Source>,
    pub warnings: Vec<SchemaError>,
    /// The index in `list` of each `redefine` element's document, by the index of its own
    pub redefined: Vec<(usize, NodeId, usize)>,
    /// Namespaces without a schema that could be loaded, for which there is one here
    built_in: Vec<usize>,
    /// None while the document is being loaded
    loaded: HashMap<(PathBuf, String), Option<usize>>,
    /// By text and namespace. The main document may have no path, and a file can have
    /// copies.
    texts: HashMap<(String, String), Vec<Loaded>>,
    /// The main document and the first import of each other namespace. As in libxml2, later
    /// imports of a namespace are not loaded, which the specification allows.
    imported: HashMap<String, Imported>,
}

struct Imported {
    location: Location,
    /// None while the document is being loaded
    index: Option<usize>,
}

struct Loaded {
    location: Location,
    /// None while the document is being loaded
    index: Option<usize>,
    /// The documents that it refers to. None for one that is being loaded or is missing.
    references: Vec<Option<usize>>,
}

#[derive(Clone)]
enum Location {
    File(PathBuf),
    Remote,
}

impl Location {
    /// What relative references are relative to. None if they are remote.
    fn directory(&self) -> Option<&Path> {
        match self {
            Location::File(path) => Some(path.parent().unwrap_or(Path::new(""))),
            Location::Remote => None,
        }
    }

    fn file(&self) -> Option<String> {
        match self {
            Location::File(path) if path.as_os_str().is_empty() => None,
            Location::File(path) => Some(path.to_string_lossy().into_owned()),
            Location::Remote => None,
        }
    }

    fn is_same_file(&self, other: &Location, files: &dyn SchemaFiles) -> bool {
        let (Location::File(own), Location::File(other)) = (self, other) else {
            return false;
        };
        let canonical = |path: &Path| files.canonicalize(path).ok();
        own == other || canonical(own).is_some_and(|own| canonical(other) == Some(own))
    }

    fn is_beside(&self, other: &Location, files: &dyn SchemaFiles) -> bool {
        let (own, other) = (self.directory(), other.directory());
        let canonical = |directory: Option<&Path>| {
            // An empty path is the working directory.
            files.canonicalize(&directory?.join(".")).ok()
        };
        own == other || canonical(own).is_some_and(|own| canonical(other) == Some(own))
    }
}

impl<'a> Sources<'a> {
    pub fn load(
        document: &Document,
        base: Option<&str>,
        files: &'a dyn SchemaFiles,
    ) -> Result<Sources<'a>, SchemaError> {
        let mut sources = Sources {
            files,
            list: Vec::new(),
            warnings: Vec::new(),
            redefined: Vec::new(),
            built_in: Vec::new(),
            loaded: HashMap::new(),
            texts: HashMap::new(),
            imported: HashMap::new(),
        };
        let working_directory = Location::File(PathBuf::new());
        let base = location(base.unwrap_or_default(), &working_directory, files);
        sources.add(document.copy_document(true), &base, None, 0)?;
        // At the end, since a later import can have a file for the namespace.
        while let Some(index) = sources.built_in.pop() {
            let (namespace, text) = BUILT_IN[index];
            if sources.list.iter().any(|source| source.target == namespace) {
                continue;
            }
            let input = Input::utf8(text.as_bytes().to_vec());
            let parsed = parse_document(input, ParseOptions::default());
            sources.add(parsed.document, &working_directory, None, 0)?;
        }
        Ok(sources)
    }

    /// Adds a document and what it refers to. `including` is the namespace of the document
    /// that includes it. Returns its index, or None if it is still being loaded.
    fn add(
        &mut self,
        document: Document,
        base: &Location,
        including: Option<&str>,
        depth: usize,
    ) -> Result<Option<usize>, SchemaError> {
        if depth > MAX_DEPTH {
            return Err(SchemaError::new(
                "The includes are nested too deep.".to_owned(),
            ));
        }
        let Some(root) = document.element_children(NodeId::DOCUMENT).next() else {
            let message = "The schema document has no document element.";
            return Err(SchemaError::new(message.to_owned()));
        };
        if local_name(&document, root) != Some("schema") {
            let message = "The XML document is not a schema document.";
            return Err(SchemaError::new(message.to_owned()));
        }
        let own_target = attribute(&document, root, "targetNamespace");
        if own_target.as_deref() == Some("") {
            let message = "The attribute 'targetNamespace' of a schema is empty.";
            return Err(SchemaError::new(message.to_owned()));
        }
        let is_chameleon = own_target.is_none() && including.is_some_and(|ns| !ns.is_empty());
        let target = own_target.or(including.map(str::to_owned));
        let target = target.unwrap_or_default();

        if including.is_none() {
            self.imported.insert(
                target.clone(),
                Imported {
                    location: base.clone(),
                    index: None,
                },
            );
        }

        let key = (text(&document, root), target.clone());
        let files = self.files;
        let same = self.texts.entry(key.clone()).or_default();
        let beside = |loaded: &&Loaded| loaded.location.is_beside(base, files);
        if let Some(loaded) = same.iter().find(beside) {
            return Ok(loaded.index);
        }
        let position = same.len();
        same.push(Loaded {
            location: base.clone(),
            index: None,
            references: Vec::new(),
        });

        let mut references = Vec::new();
        let mut imports = Vec::new();
        let mut redefines = Vec::new();
        for child in document.element_children(root) {
            let directive = local_name(&document, child).unwrap_or_default();
            if !matches!(directive, "include" | "import" | "redefine") {
                continue;
            }
            let at_child = |message: String| SchemaError {
                message,
                file: base.file(),
                line: document.line(child),
            };
            let found = attribute(&document, child, "schemaLocation");
            if directive == "import" {
                let namespace = attribute(&document, child, "namespace").unwrap_or_default();
                if namespace == target {
                    let message = format!(
                        "A schema can't import its own namespace '{target}'. [src-import.1]"
                    );
                    return Err(at_child(message));
                }
                references.push(self.import(
                    &namespace,
                    found.as_deref(),
                    base,
                    depth,
                    at_child,
                )?);
                imports.push(namespace);
                continue;
            }
            let Some(found) = found else {
                return Err(at_child(format!(
                    "Element '{directive}': The attribute 'schemaLocation' is required but missing."
                )));
            };
            let failed = |reason: String| {
                at_child(format!(
                    "Failed to load the document '{found}' for inclusion: {reason}"
                ))
            };
            let index = self
                .file(&found, base, &target, |sources, included, location| {
                    let own = included
                        .element_children(NodeId::DOCUMENT)
                        .next()
                        .and_then(|root| attribute(&included, root, "targetNamespace"));
                    if own.is_some_and(|own| own != target) {
                        let message = "its target namespace is another one [src-include.2.1]";
                        return Err(failed(message.to_owned()));
                    }
                    sources.add(included, location, Some(&target), depth + 1)
                })?
                .map_err(failed)?;
            references.push(index);
            if directive == "redefine" {
                let index = index.ok_or_else(|| failed("it redefines itself".to_owned()))?;
                redefines.push((child, index));
            }
        }
        // The same text in another directory is a copy only if it refers to the same documents.
        let same = self.texts.get_mut(&key).expect("it was added above");
        let copied = same
            .iter()
            .find(|loaded| loaded.index.is_some() && loaded.references == references)
            .and_then(|loaded| loaded.index);
        let index = copied.unwrap_or(self.list.len());
        same[position].index = Some(index);
        same[position].references = references;
        if copied.is_some() {
            return Ok(copied);
        }
        for (element, redefined) in redefines {
            self.redefined.push((index, element, redefined));
        }
        self.list.push(Source {
            document,
            file: base.file(),
            root,
            target,
            is_chameleon,
            imports,
        });
        Ok(Some(index))
    }

    fn import(
        &mut self,
        namespace: &str,
        location: Option<&str>,
        base: &Location,
        depth: usize,
        at_import: impl Fn(String) -> SchemaError,
    ) -> Result<Option<usize>, SchemaError> {
        let failure = match location {
            None => None,
            Some(location) => {
                if let Some(first) = self.imported.get(namespace) {
                    let index = first.index;
                    let same = self::location(location, base, self.files);
                    if !same.is_same_file(&first.location, self.files) {
                        let file = first.location.file();
                        let message = format!(
                            "Skipping the import of '{location}': the namespace '{namespace}' \
                             already has the schema '{}'",
                            file.as_deref().unwrap_or("in_memory_buffer")
                        );
                        self.warnings.push(at_import(message));
                    }
                    return Ok(index);
                }
                let found = self.file(location, base, namespace, |sources, document, found| {
                    let root = document.element_children(NodeId::DOCUMENT).next();
                    let target =
                        root.and_then(|root| attribute(&document, root, "targetNamespace"));
                    if target.as_deref().unwrap_or_default() != namespace {
                        return Err(SchemaError::new(format!(
                            "The schema '{location}' was imported for the namespace '{namespace}', \
                             but it is for another one. [src-import.3.1]"
                        )));
                    }
                    sources.add(document, found, None, depth + 1)
                })?;
                match found {
                    Ok(index) => {
                        if let Some(first) = self.imported.get_mut(namespace) {
                            first.index = index;
                        }
                        return Ok(index);
                    }
                    Err(reason) => Some(reason),
                }
            }
        };
        let built_in = BUILT_IN.iter().position(|(known, _)| *known == namespace);
        if let Some(index) = built_in {
            self.built_in.push(index);
        } else if let (Some(location), Some(reason)) = (location, failure) {
            let message = format!("Skipping the import of '{location}': {reason}");
            self.warnings.push(at_import(message));
        }
        Ok(None)
    }

    /// Gives a file to `add`, unless it was loaded for the namespace before. The inner error
    /// is why there is no file. One that can't be used is an outer error.
    fn file(
        &mut self,
        found: &str,
        base: &Location,
        namespace: &str,
        add: impl FnOnce(&mut Self, Document, &Location) -> Result<Option<usize>, SchemaError>,
    ) -> Result<Result<Option<usize>, String>, SchemaError> {
        let location = location(found, base, self.files);
        let Location::File(path) = &location else {
            return Ok(Err("only local files are loaded".to_owned()));
        };
        let bytes = match self.files.read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Err(error.to_string()))
            }
            Err(error) => return Err(SchemaError::new(format!("{}: {error}", path.display()))),
        };
        let key = self
            .files
            .canonicalize(path)
            .unwrap_or_else(|_| path.clone());
        let key = (key, namespace.to_owned());
        if let Some(&index) = self.loaded.get(&key) {
            return Ok(Ok(index));
        }
        self.loaded.insert(key.clone(), None);
        let parsed = parse_document(decode(bytes), ParseOptions::default());
        if !parsed.is_well_formed() {
            let reason = parsed.errors.last().map(ToString::to_string);
            return Err(SchemaError::new(format!(
                "{}: {}",
                path.display(),
                reason.unwrap_or_default()
            )));
        }
        let index = add(self, parsed.document, &location)?;
        self.loaded.insert(key, index);
        Ok(Ok(index))
    }
}

/// Other encodings are errors: a schema without what it imports allows more.
fn decode(bytes: Vec<u8>) -> Input {
    match detect_encoding(&bytes) {
        Encoding::Utf8 => Input::utf8(bytes),
        Encoding::Utf16Le => Input::utf16(&bytes, false),
        Encoding::Utf16Be => Input::utf16(&bytes, true),
        Encoding::Contradicted(name) => Input::contradicted(&name),
        Encoding::Other(name) => match name.to_ascii_uppercase().as_str() {
            "US-ASCII" | "ASCII" if bytes.is_ascii() => Input::utf8(bytes),
            "ISO-8859-1" | "LATIN1" => {
                let text: String = bytes.into_iter().map(char::from).collect();
                Input::utf8(text.into_bytes())
            }
            _ => Input::unsupported(&name),
        },
    }
}

/// `reference` against the location of the document that has it
fn location(reference: &str, base: &Location, files: &dyn SchemaFiles) -> Location {
    let path = match reference.split_once(':') {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("file") => {
            match rest.strip_prefix("//") {
                Some(rest) => &rest[rest.find('/').unwrap_or(0)..],
                None => rest,
            }
        }
        // One letter is a drive of Windows.
        Some((scheme, _)) if scheme.len() > 1 && !scheme.contains(['/', '\\']) => {
            return Location::Remote;
        }
        _ => reference,
    };
    let Some(directory) = base.directory() else {
        return Location::Remote;
    };
    let written = directory.join(path);
    if path.contains('%') && files.canonicalize(&written).is_err() {
        return Location::File(directory.join(percent_decoded(path)));
    }
    Location::File(written)
}

fn percent_decoded(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        let digit = |index: usize| {
            after
                .get(index)
                .and_then(|&digit| (digit as char).to_digit(16))
        };
        match (byte, digit(0), digit(1)) {
            (b'%', Some(high), Some(low)) => {
                bytes.push((high * 16 + low) as u8);
                rest = &after[2..];
            }
            _ => {
                bytes.push(byte);
                rest = after;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn text(document: &Document, root: NodeId) -> String {
    let options = save_options::AS_XML | save_options::NO_DECLARATION;
    let output = serialize::write(document, root, Some(b"UTF-8"), b"", options)
        .expect("only HTML output is unsupported");
    String::from_utf8_lossy(&output.bytes).into_owned()
}

/// The name of an element of XSD, or None for another element
pub(super) fn local_name(document: &Document, element: NodeId) -> Option<&str> {
    let namespace = document.namespace(element)?;
    let name = document.node_name(element)?;
    (namespace.href == XSD).then(|| std::str::from_utf8(name).ok())?
}

/// An attribute of XSD, with its white space collapsed
pub(super) fn attribute(document: &Document, element: NodeId, name: &str) -> Option<String> {
    let value = raw_attribute(document, element, name)?;
    let words = value.split([' ', '\t', '\n', '\r']);
    Some(
        words
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
    )
}

pub(super) fn raw_attribute(document: &Document, element: NodeId, name: &str) -> Option<String> {
    document.attributes(element).iter().find_map(|&id| {
        let NodeKind::Attribute(attribute) = document.node_kind(id) else {
            return None;
        };
        (attribute.name.ns.is_empty() && &*attribute.name.local == name)
            .then(|| String::from_utf8_lossy(&attribute.value).into_owned())
    })
}
