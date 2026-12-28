# XML

This page explains how lobzique handles XML, and why. The differences from Nokogiri
are in [departures.md](departures.md). The checks are in [testing.md](testing.md).

lobzique supports:

- parsing: `XML::Document.parse`, `XML()`, `XML.fragment`, and `Node#parse` in XML
  documents
- streaming: `XML::Reader` and `XML::SAX`
- building: `XML::Builder` and the HTML builders
- canonicalization: Canonical XML 1.0 and 1.1, and Exclusive XML Canonicalization 1.0
- validation: `XML::Schema`, for XSD 1.0

It does not support XSLT, DTD validation, RELAX NG, XInclude, external entities, XSD
1.1, or the namespace axis in XPath.

## The specification, not libxml2

The specifications of XML and of namespaces define the tree of a well-formed document.
libxml2 conforms to them, so the tree is the same as in Nokogiri. Office files, SVG,
SAML messages and API responses are normally well-formed.

libxml2 has its own behavior at the edges. There, lobzique follows the specification.

- **Errors.** `STRICT` raises `XML::SyntaxError` at the first fatal error. The default,
  `RECOVER`, puts errors in `document.errors` and continues after common ones
  ([Recovery](#recovery)). `Reader`, SAX and schema documents never continue. An
  undefined namespace prefix is not a fatal error, as in Nokogiri.
- **Entities.** Entities from the internal subset are expanded, with a limit. An entity
  that cannot be expanded, such as `&nbsp;` with the doctype of XHTML, stays an
  `EntityReference` node. External entities and DTDs are never loaded.
- **`NOBLANKS`** removes white space between elements, but not below
  `xml:space="preserve"`.
- **Encodings.** The core reads UTF-8 and UTF-16. Ruby transcodes other encodings
  first.
- **Parse options.** `RECOVER`, `STRICT`, `NOBLANKS` and `HUGE` have an effect. `NONET`
  and `NOENT` describe what always happens. The other options are ignored.

These behaviors of libxml2 are kept, because gems depend on them:

- `to_html` works in XML documents. inline_svg ends each image with it.
- Without `replace_entities`, SAX gives `&amp;` in an attribute as `&#38;`. multi_xml
  decodes each value for that reason.
- A `StandardError` from the `read` method of an IO ends a SAX parse with a warning.
  simple_xlsx_reader depends on it.

## Recovery

`RECOVER` is the default, and few callers look at `errors`. If each fatal error ended the
parse, one bare `&` in a feed would remove all the items after it.

The tree builder goes on after the errors that real documents have:

- a bare `&` or `<`, a reference without its `;`, to an invalid character or to an
  undeclared entity;
- an end tag that doesn't match, or without its `>`;
- attributes without quotes, a value or space between them, `<` in one, and the
  same one twice;
- characters that aren't allowed, and invalid UTF-8;
- an XML declaration that is malformed or not at the start;
- a declared encoding that nothing reads: the input is read as UTF-8, and
  `document.encoding` is `nil`;
- `]]>` in text and `--` in a comment.

The tree is libxml2's, however odd: an end tag ends the innermost element whatever its
name, and after an attribute without quotes the rest of the tag is text. A better
guess would be one more difference from Nokogiri, for documents that have no right
answer. [departures.md](departures.md#xml-parsing) lists where libxml2 loses text and lobzique doesn't.

It doesn't go on after limits and entity loops, errors in the DTD, markup that never
ends, bytes invalid in an encoding other than UTF-8, or a second root.

Fatal errors have a limit of their own among the 100 that are kept, so that namespace
errors can't hide them: `Schema.from_document` refuses a document by them.

## Parser

The core has its own tokenizer, written to the grammar of XML 1.0, fifth
edition, and Namespaces in XML 1.0. quick-xml checks little of
well-formedness and returns the internal subset as raw text, so most of
the checks would have to be written on top of it anyway. roxmltree conforms
well, but only builds read-only trees and can't stream. A tokenizer of the
core's own can:

- take input a chunk at a time, so a long parse handles interrupts
  (memory model, rule 4) and `Reader` and SAX can stream;
- report the byte offset, line and column of each error;
- check names, duplicate attributes, namespace constraints and entity
  limits;
- stay inside `#![forbid(unsafe_code)]`.

It has three consumers:

1. **The tree builder**, into the arena: `XML::Document.parse`,
   `Nokogiri::XML()`, `XML.fragment`, and `Node#parse`/`in_context` in XML
   documents, which parses with the context node's namespaces in scope.
2. **`XML::Reader`**: a pull cursor over the tokenizer, with no arena.
   `outer_xml` and `inner_xml` buffer the current node's subtree.
3. **SAX**: each event is taken from the parser, then delivered to the Ruby
   handler. The parser is borrowed only while it finds the event, so
   memory-model rule 3 holds without anything new.

## Canonicalization

The specifications define each byte of the output, and the signer used a different
implementation. So the specifications are the reference here, not libxml2. A wrong byte
makes a digest different, and the signature check then fails.

For whole documents and subtrees, which signatures cover, the output is the same as that
of libxml2 on random documents. There are two exceptions: `xml:base` in version 1.1, and
the line feed next to a comment or processing instruction that is canonicalized alone.
Other differences occur only in node sets that omit attributes, namespaces or single
ancestors.

## XSD validation

samlr and ruby-saml validate messages against the SAML schemas. SAML messages come from
the browser before login, and a bug here can let an attacker log in. Validation also
protects against wrapped messages, so it is not an option to turn it off.

**What the schemas need.** Sequences, choices and groups; extension and restriction,
abstract types and `xsi:type`; wildcards, mostly `##other` and lax; enumerations,
lists, a union and a few facets; `import` and `include` of local files. samlr
also bundles `XMLSchema.xsd`, which nothing loads.

**Our own validator**, in `crates/lobzique-core/src/xml/schema/`, without new
dependencies. Four crates were compared with libxml2 on 15,636 validations of
SAML messages first. xsd-schema 0.4.1 and nimloth-xsd 0.4.0 differed only where
libxml2 departs from the specification, oxixml-schema 0.1.3 came close, and
uppsala 0.12.4 refused `anyURI` values that occur in real messages. Only xsd-schema
can validate the arena; parsing a message again with another parser is the
mismatch that ruby-saml's bypasses of 2024–25 came from. A trial with it showed
that it costs more than it gives:

- 26 more crates, a library of 7.5 MB on arm64 macOS (3.2 MB with our own
  validator, 2.6 MB without any), and Rust 1.88 to build the gem from source;
- it keeps the names of each document for good, compiles references that lead
  nowhere, and takes `xsi:type` for a declaration, so much of a wrapper around it
  only corrects it;
- one maintainer and a first release in 2026, for code that decides who logs in.

It covers all of XSD 1.0 but `cos-particle-restrict`, which libxml2 doesn't check
either, so that also schemas other than SAML's work. caxlsx's OOXML schemas do.

**Fail closed.** What the validator doesn't support, can't resolve or can't finish is an
error, of the schema or of the document. Wrongly rejecting a message breaks a login;
wrongly accepting one can let someone in. The elements and attributes of schema documents
are checked against a table, so a feature of XSD 1.1 is an error too.

**Hostile documents.** Validation stops after 1,000 errors, messages are
shortened, `xsi:schemaLocation` is never followed, and nothing is loaded from the
network. Names of documents are looked up in the schema and never added to it. A child
takes one step in the content model, however large `maxOccurs` is, and patterns
match in linear time.

**Testing.** `script/differential --mode schema` compares verdicts with Nokogiri's on
ruby-saml's messages and random mutations of them; `--rounds` and `--seed` make
it a fuzzer with an oracle. It does the same with
random schemas, which use what the SAML ones don't. The `xml_schema` fuzz target looks for
panics, and for a schema that says something else when it is included. Run once
by hand, the W3C's XSD test suite (w3c/xsdtests, the tests for 1.0 with one schema
document) agrees on 38,857 of 39,232 schemas and documents, and most of the others are
schemas that break `cos-particle-restrict`. xsd-schema agreed on 38,905.
