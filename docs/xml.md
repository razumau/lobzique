# XML support

A plan to replace plan.md decision 4 ("HTML first, XML users wait"). Today
`XML::Document.parse`, `Nokogiri::XML()`, `Reader`, SAX and `Builder` are
missing, and on the facade they raise `NotImplementedError`
(`facade/lib/nokogiri/unsupported.rb`). So the facade works only for apps
without XML gems, and Campfire's suite shows how thin that line is: Action
Dispatch parses any `*xml` response with `XML::Document.parse`, so
`assert_select` on an SVG avatar fails (`docs/app-suites.md`).

## Status

Tier 1 is done: the tokenizer, the tree builder,
`XML::Document.parse`, `XML()`, `XML.fragment`, `Node#parse` in XML documents,
`remove_namespaces!`, `XML::Reader`, `to_html` in XML documents, the facade's
stubs, conformance tests, the differential's XML mode and fuzz targets for the
tree builder and `Reader`. On the facade, the suites of inline_svg 1.10.0 and
creek pass, and roo's except the two tests that write XML with `Builder` (tier
2). They were run by hand, not yet by a script. What building it showed:

- **xmlconf can't be a fixture.** James Clark's cases may be redistributed
  only as his unmodified archive. `script/fetch_xmlconf` downloads the suite,
  pinned by checksum, into `tmp/xmlconf/`, as the crawl is.
- **The trees do differ from Nokogiri's in one well-formed case**: attribute
  defaults declared in the internal subset, which libxml2 applies only with
  `DTDATTR`. lobzique follows the spec. ARCHITECTURE.md has the rest.
- **Undefined namespace prefixes aren't fatal**, in Nokogiri's `STRICT`
  either, so the element keeps `prefix:name` as its name.
- **`HUGE` is read**: it allows deeper trees, as in libxml2.
- **inline_svg can't work without `to_html` in XML documents.** It ends every
  image with `document.to_html`, and each transformation parses that again. So
  libxml2's HTML serializer is ported after all, for XML documents only.

Tier 2 is done: `add_namespace_definition`, `namespace=`,
`default_namespace=`, `create_element` with `xmlns`, `XML::Builder` and the
HTML builders. Nokogiri's suites for them (`test/fixtures/nokogiri/xml/test_builder.rb` and `namespaces/`)
run as they are on the facade, except two tests, listed there with reasons.
Run by hand on the facade, the suites of roo 4.0.0 and rubyXL 3.4.39 give the
same results as on Nokogiri, and representable 3.4.0's all but one test, which
parses XML with mismatched end tags and expects libxml2's recovery. What
building it showed:

- **Gems compare `Namespace` objects**, so a document now has one for each
  prefix and URI.
- **libxml2 can write a node into the wrong namespace** when a prefix has
  different URIs along its ancestors. lobzique keeps the definition that it
  drops. This, and `xmlns=""`, are the differences that random sequences of
  building and moving nodes found; ARCHITECTURE.md has both.
- **fog is not run yet.** The SAML gems ran with tier 4.

Tier 3 is done: `XML::SAX::Parser`, `ParserContext`, `PushParser` and
`Document`. The tokenizer takes input in pieces, so `Reader` streams from an IO
too. Nokogiri's suites (`test/fixtures/nokogiri/xml/sax/`) run as they are on
the facade, except the tests listed there with reasons. Run by hand on the
facade, the suites of nori, multi_xml, sax-machine, simple_xlsx_reader, fog-xml
and ActiveSupport's two `XmlMini` Nokogiri backends give the same results as on
Nokogiri. What building it showed:

- **How the input is cut changes no event**, only where long text is split. The
  tokenizer waits until all of the next markup is there (`xml/lookup.rs`), and
  the fuzz targets compare each parse in pieces with a whole one.
- **Gems decode attribute values.** Without `replace_entities`, libxml2 gives
  `&amp;` in an attribute as `&#38;`, and multi_xml unescapes each value for
  that. So this is kept, though it is no value that XML 1.0 has.
- **Gems need errors of the IO swallowed.** simple_xlsx_reader parses a stream
  that raises when it is read again. As in Nokogiri, a `StandardError` from
  `read` ends the input of a SAX parse, with a warning.
- **`HTML4::SAX` is not part of this.** Only truncato uses it.

Tier 4 is done: `Document#canonicalize` with its block, `Node#canonicalize`, and
the three modes. Nokogiri's suite (`test/fixtures/nokogiri/xml/test_c14n.rb`)
runs on the facade except one test, listed there. Run by hand on the facade,
akami's suite and activemerchant's CyberSource tests give the same results as on
Nokogiri, apart from the 10 of the latter that validate requests against an XSD.
What building it showed:

- **Only schemas now separate the SAML gems from the facade.** Each failure
  of the suites of ruby-saml, saml_idp and samlr there is a call to `XML.Schema`
  or `XML::Schema`. With validation stubbed out on both sides, the results are the
  same as on Nokogiri. saml_idp itself validates nothing; its tests do,
  through ruby-saml.
- **libxml2 has the test vectors.** Its canonicalization cases are the examples
  of the W3C specifications, the W3C interop cases for 1.1 and Merlin Hughes's,
  so `test/fixtures/libxml2/c14n` holds them. Their node sets use the
  namespace axis, so `test/xml/test_c14n.rb` has them in Ruby.
- **libxml2 differs from the specifications only at the edges**: node sets
  that take attributes, namespaces or single ancestors out, and `xml:base` in 1.1.
  Whole documents and subtrees, which is what signatures cover, are the same in
  random documents, apart from `xml:base` and the line feed next to a comment or
  processing instruction canonicalized alone. ARCHITECTURE.md has the list.
- **`Node#canonicalize` is native.** Nokogiri's asks a Ruby block about every node
  of the document, and the block walks up the ancestors each time.

Tier 5, schemas, is done: `XML::Schema` with `validate` and `valid?`, for XSD 1.0.
Nokogiri's suite (`test/fixtures/nokogiri/xml/test_schema.rb`) runs on the facade
except two tests, listed there. Run by hand on the facade, the suites of
ruby-saml 1.18.1 and samlr 2.7.2 give the same results as on Nokogiri, with
validation. So does caxlsx's, which validates what it writes with the OOXML
schemas. What building it showed:

- **`xsi:type` can't stand in for a declaration.** A root, or a child under a strict
  wildcard, that nothing declares isn't valid with the name of a known type,
  and no element is with an abstract one. This is what libxml2 does.
- **An import that can't be read is an error**, unless there is no file. Without its
  declarations a lax wildcard would let anything through.
- **activemerchant's CyberSource tests** with an XSD are not run yet.

## What exists before this plan

- `xml/serialize.rs`: libxml2's `xmlSaveTree`, so `to_xml`, `write_xml_to`
  and `SaveOptions` work.
- `dom/namespace.rs`: namespaces, definitions and scopes.
- XPath with `register_ns`, `register_variable` and prefixed node tests.
  `Searchable` already passes `document.root.namespaces` by default.
- The CSS visitor takes `namespaces:` and `doctype: :xml`.
- `XML::Document.new`: elements made with `Node.new` are in no namespace.

Missing: a parser, the APIs built on one (fragments in XML documents,
`Reader`, SAX), adding namespace definitions, `Builder`, and C14N. All of these
have since been built.

## Decision: the spec, not libxml2

On well-formed input the XML and Namespaces specs fix the tree, and libxml2
conforms to them, so the tree matches Nokogiri's at no cost. Office files,
SVG from tools, SAML messages and API responses are well-formed. libxml2's
own behavior matters only at the edges, and there lobzique follows the
spec, or a choice listed in ARCHITECTURE.md's departures where the spec has
none:

- **Errors.** `STRICT` raises `XML::SyntaxError` at the first fatal error.
  Nokogiri's default `RECOVER` has each error in `document.errors`, and goes on
  after those below. After any other the tree built so far is returned.
  `Reader`, SAX and the documents of schemas never go on.
- **Entities.** Character references and the five predefined entities are
  expanded, as in libxml2. Entities declared in the internal subset are
  expanded too, as the Infoset has it, with a limit on expansion. libxml2
  without `NOENT` keeps them as `EntityReference` nodes. Here only what can't
  be expanded is one, such as `&nbsp;` with the doctype of XHTML, so that it is
  written back as it was. External
  entities and DTDs are never loaded, which Nokogiri's defaults (`NONET`,
  no `DTDLOAD`) already do.
- **`NOBLANKS`.** Whitespace-only text between elements is dropped, except
  under `xml:space="preserve"`. libxml2 decides with a heuristic
  (`areBlanks`) that gives the same result on data-oriented XML.
- **Encodings.** UTF-8 and UTF-16, which the spec requires, detected from
  the byte order mark or the XML declaration (Appendix F). Others are
  transcoded in Ruby before the core sees them, as the HTML4 names do. One that
  Ruby doesn't know is an error (recovery, below).
- **Messages, line and column numbers, error codes** are lobzique's.
  `XML::SyntaxError` and its attributes keep Nokogiri's names.
- **Parse options.** Each option's constant exists. `RECOVER`, `STRICT`,
  `NOBLANKS` and `HUGE` are read. `NONET` and `NOENT` describe what always
  happens. The rest are ignored.

## Decision: recovery

At first every fatal error ended the parse. But the default is `RECOVER`, and few
callers look at `errors`, so one bare `&` in a feed silently dropped every item after
it. Now the tree builder goes on after the errors that real documents have:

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
answer. ARCHITECTURE.md lists where libxml2 loses text and lobzique doesn't.

It doesn't go on after limits and entity loops, errors in the DTD, markup that never
ends, bytes invalid in an encoding other than UTF-8, or a second root.

Fatal errors have a limit of their own among the 100 that are kept, so that namespace
errors can't hide them: `Schema.from_document` refuses a document by them.

## Parser

The core gets its own tokenizer, written to the grammar of XML 1.0, fifth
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

Each is an entry point that takes untrusted input, so each gets a fuzz
target.

## Tiers

The gems are those the inventory lists for each API (`inventory/summary.md`,
the "XML gems" column).

| tier | what | who needs it |
|---|---|---|
| 1 | the parser and tree builder; `XML.parse`, `XML()`, `XML.fragment`, `Node#parse` in XML documents; XPath and CSS in XML documents (case-sensitive names, the root's namespaces); `remove_namespaces!`; processing instruction, CDATA and DTD nodes from the parser; `Reader` | actionpack (`parsed_body` for XML responses), inline_svg, docx and roo when they read, creek, activemerchant, feedjira |
| 2 | adding namespace definitions (`add_namespace_definition`, `namespace=`, `default_namespace=`, `create_element` with `xmlns`); `Builder` and `Builder.with`, ported from Nokogiri's Ruby | rubyXL, representable, roo's and fog's builders, the request and logout messages of SAML gems |
| 3 | `XML::SAX::Parser`, `PushParser` and `Document` | ActiveSupport's `XmlMini` Nokogiri backends, nori, multi_xml, sax-machine, simple_xlsx_reader, fog-xml |
| 4 | `canonicalize`: exclusive C14N 1.0, with the inclusive prefix list; then C14N 1.0 and 1.1 | signature checks in ruby-saml, saml_idp, samlr, akami, activemerchant |

Tier 1 alone makes the facade work for Campfire and for apps whose only XML
gems read documents. Each tier ends with the facade's stubs for it removed,
`inventory/scope.yml` updated, and its gems' suites run through `measure:apps`
or from `test/fixtures`.

Tier 5, added later, is `XML::Schema` (below).

C14N fixes the output byte for byte, and the signer used its own
implementation, so conforming to the spec is what counts here, not
matching libxml2. A wrong byte makes a digest mismatch, so bugs fail
closed.

## Testing

- **Parsing.** The W3C XML Conformance Test Suite (xmlconf), fetched into
  `tmp/xmlconf`: well-formed cases must parse to the expected output, and
  not-well-formed cases must fail.
- **Differential.** `script/differential` gets an XML mode: on the
  well-formed xmlconf cases and Nokogiri's XML test files, the tree dump,
  `to_xml`, and what the contract's XPath and CSS find must match
  Nokogiri. Malformed input is compared only for "does it raise under
  `STRICT`". The differences are listed in `known.yml`.
- **C14N.** The test vectors of the W3C specs, plus differential runs
  against Nokogiri on signed SAML documents and adversarial variants
  (comments, whitespace, namespace redeclarations, wrapped signatures).
- **Ported suites.** Nokogiri's XML tests that only use in-scope API, run on
  both roots as the existing behavior tests are.
- **Fuzzing.** Targets for the tree builder, `Reader`, SAX and
  `canonicalize`, and the Ruby XML API in `fuzz/ruby/xml.rb`, with Nokogiri as
  the oracle for exceptions.

## Out of scope

XSLT, DTD validation, RelaxNG, XInclude, external entities, XSD 1.1, and the
namespace axis in XPath (decision 2). `XML.RelaxNG` keeps raising
`NotImplementedError` on the facade.

## Decision: XSD

samlr validates every response it parses, and ruby-saml every message, against
the SAML schemas they bundle. SAML is where libxml2 is most exposed, as the XML
comes from the browser before login, and where a bug is an authentication bypass.
Turning validation off isn't an answer: it is one of the defenses against
wrapped messages.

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
