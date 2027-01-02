# Differences from Nokogiri

This is the full list of the places where lobzique deliberately does not do what
Nokogiri does. The [README](../README.md) has the differences that most apps can
see.

The comparison is with Nokogiri 1.20.0 and libxml2 2.13. A difference that is not
in this list is a bug. Please report it.

The accepted differences that the comparison scripts find on real inputs are in
[`test/differential/known.yml`](../test/differential/known.yml), each with a
reason.

## Not implemented

On the [facade](../facade/README.md), each of these raises an error that names
the missing feature. Issue
[#24](https://github.com/razumau/lobzique/issues/24) collects requests for them.

- XSLT, RELAX NG, XSD 1.1
- XInclude
- DTD validation, the nodes for DTD declarations, `create_entity` and
  `create_external_subset`
- `HTML4::SAX`
- The CSS syntax tree: `CSS.parse`, `CSS::Node`, `CSS::Tokenizer`
- `Slop`
- `Node#description` in HTML documents, and the HTML 4 element and entity tables

External entities and external DTDs are never loaded. No option changes this.

## Nodes and documents

| what | Nokogiri | lobzique | why |
|---|---|---|---|
| `NodeSet` storage | C methods over libxml2's `xmlNodeSet` | the same methods in Ruby over an Array (`xml/node_set.rb`); native results come through `NodeSet.wrap`, Nokogiri's `noko_xml_node_set_wrap` | nothing native is needed, and Ruby's GC already handles an Array |
| attribute values | text node children of the `Attr` node | bytes on the `Attr` node, which has no children; reparenting into an attribute raises "cannot reparent" | nothing in the contract reads an attribute's children; one fewer node per attribute |
| cycles | `reparent_node_with` raises after libxml2 has linked the cycle, leaving both nodes out of the document | raises the same error before changing anything | a corrupt tree helps nobody |
| a node put next to itself, or next to a node with no parent | `reparent_node_with` unlinks the node, then raises "Could not reparent node" | raises the same error before changing anything | as for cycles |
| a NodeSet after text is reparented | holds the original libxml2 node, which gets a new object, unlinked | holds the object, now pointing at the copy in the tree | a NodeSet holds objects, not nodes (`NodeSet` storage, above) |
| `native_content=` with an entity reference other than the predefined five | an entity reference node, which `to_html` can't serialize | text, as written | no entity reference nodes; `content=` escapes `&`, so only a direct call reaches this |
| names, prefixes and namespace URIs that aren't UTF-8 | kept as bytes | `ArgumentError` | they are atoms shared with the parser and XPath engine; only callers of `Node.new`, `add_namespace_definition` and the like can give one |
| `XML::Namespace` objects | one per libxml2 `xmlNs`, shared by the nodes that use it | one per prefix and URI in a document, so equal definitions in two places are the same object | the arena keeps namespaces as names, not objects; gems compare the namespace of a node with a definition |
| `xmlns=""` | a namespace with an empty URI, in `namespace` and its `href` | no namespace: `namespace` is `nil`. The definition is kept, and stops `namespace_inheritance`, but a copy to another document doesn't get one | Namespaces in XML 1.0, 6.2 |
| a namespace whose prefix has no matching definition in scope (`namespace=` where the prefix means something else, or a node moved away from its definition) | a definition further down can be dropped as if it were in scope, and an attribute copied to another document can lose its namespace | the definition and the namespace are kept | the output would have the nodes in another namespace, or in none |
| `Node#pointer_id` | the libxml2 node's address | the address of the document's data, which doesn't move, and the node id | arena nodes have no address of their own; the value is still unique among live nodes, which is what `==` needs |
| `Node#line` | of parsed nodes, HTML ones too; of a CDATA section or an entity reference, that of the node before it | in XML the line where the markup of the node ends, as libxml2 has it; 0 in HTML | html5ever reports lines per token, not per node |
| native parser module | `Gumbo` | `Html5ever`; on the facade also `Gumbo` | named after the engine it binds |
| threads while parsing | `Timeout` and other threads wait for the parse | interrupts are handled, and threads may switch, between 64 KB chunks; the GVL is held | a long parse stalls neither the process nor `Timeout` ([memory model](architecture.md#memory-model), rule 4) |

## CSS and XPath

| what | Nokogiri | lobzique | why |
|---|---|---|---|
| CSS | Ruby parser → XPath string → libxml2 | the same parser and visitor in the core, building an XPath tree (`CSS::Selector`) that the core evaluates as libxml2 would; `Searchable#extract_params` takes a `CSS::Selector` for a query, not a handler | searching skips writing an XPath string and parsing it again; the tree also knows which CSS rule to quote in errors |
| `CSS.xpath_for` | `CSS::Parser` builds `CSS::Node`s, which an `XPathVisitor` walks; a subclass or any object with `accept` and `prefix` can write something else | the core parses and writes the strings; `XPathVisitor` only holds the configuration, and `CSS::Parser` has only `xpath_for`. No `CSS.parse`, `CSS::Node` or `CSS::Tokenizer` | one CSS parser, the core's; the callers in the inventory (the xpath gem) pass a selector and nothing else |
| a `CSS::Node` pasted into XPath (`a:eq(@b)`) | `#<Nokogiri::CSS::Node:0x…>`, with the object's address | `#<Nokogiri::CSS::Node>` | there is no object; neither is XPath |
| XPath's `namespace` axis | `XML::Namespace` objects in node sets | `XPath::UnsupportedError` (a `SyntaxError`, code 1207) | nothing in the inventory uses it ([#20](https://github.com/razumau/lobzique/issues/20)) |
| XPath nesting | unlimited | predicates, parentheses and argument lists at most 32 deep, else `XPath::UnsupportedError` | as for CSS: each level costs stack to parse and evaluate |
| XPath `id()` | libxml2's ID table: each `id` attribute (and `name` on `a`) as it was set, the first kept, unlinked nodes included | the first element with the ID in document order, in the document and then in the context node's tree | no ID table; the same for parsed documents |
| prefixes in XPath node tests | resolved when libxml2 reaches the step | all resolved before evaluating | differs only for a step never reached, which then raises 1219 |
| custom pseudo-class handlers | called per node from inside XPath evaluation | called per node with the same arguments, but in rounds between evaluations: an evaluation that reaches an unanswered call counts it as an empty node set and notes it, the noted calls run with the arena released, and evaluation starts again until none are left | no Ruby call while the arena is borrowed; a handler may run for a few nodes Nokogiri wouldn't call it for, and runs once per node and arguments at a call site where Nokogiri may repeat it, which only side effects can tell. A call's error (no such method, `nil` returned) is raised only where an evaluation with every answer reaches it |
| errors in the visitor | `Racc::ParseError` (`:nth-child(2x)`), `NoMethodError` (`:foo(2n)`) | `CSS::SyntaxError` | the core has no Ruby errors to raise |
| `XPath::SyntaxError` text | quotes the XPath Nokogiri built, in the message and `str1` | quotes the CSS rule; class, domain and level as Nokogiri's | there is no XPath string |
| `XPath::SyntaxError` code for the XPath CSS becomes, when libxml2 can't parse it | the parse error libxml2 hits first: 1221 char out of XML range (`[x=a\b]`), 1206 invalid predicate (`[a\0]`), 1207 invalid expression, … | always 1207, "Invalid expression" | the translator knows the XPath is invalid, not where libxml2's parser would stop; codes for evaluation errors (1209, 1219, 1223) match |
| undefined namespace prefix | raised when libxml2 reaches the step | raised before evaluating | the same unless the step is never reached |
| nested parentheses in CSS | unlimited | at most 32 deep, else `CSS::SyntaxError` | the tree is recursive to translate and evaluate, about 4 KB of stack a level; real selectors nest two or three deep |
| CSS on HTML4 documents | names without a prefix match elements in no namespace, which is every element of an HTML4 parse | they match in any namespace, as in HTML5 documents | HTML4 names parse as HTML5, so `svg` has a namespace |
| `//` from a fragment, before a step with predicates | `.//p[@id]` skips the fragment's children, though `.//p` finds them: libxml2's `node()` doesn't pass a fragment, and `descendant-or-self::node()/child::p` becomes `descendant::p` only without predicates | `descendant-or-self::node()` with a step after it goes on from a fragment, so both find them; the fragment itself is still in no node set but `.` | a predicate shouldn't lose nodes; only adds nodes to what Nokogiri finds |

## HTML parsing

| what | Nokogiri | lobzique | why |
|---|---|---|---|
| `<select>` contents | dropped, as the HTML standard did before 2025 | kept, as the standard and browsers now do (customizable select) | html5ever implements the current standard; `known.yml` lists the cases |
| `<selectedcontent>` in a `<select>` | dropped, as above | filled with a copy of the selected option, or of every option if the select is `multiple`, without scripts and embedded content. This is done once, after the parse. A fragment parsed in the context of a `select` is not filled, because the select is not in the fragment. Copies count toward `max_tree_depth` and the limit on cloned elements | the HTML standard |
| CDATA sections in SVG and MathML | a CDATA node, which also takes in the text next to the section; `to_html` writes it raw, so `&lt;img&gt;` beside a section is written as `<img>` | text, as in the HTML standard; the parser makes no CDATA nodes | the output parses back as the tree it came from; sanitized output differs from Rails::HTML5's, which has Loofah's escaping of CDATA on top (`<![CDATA[a<b]]>` is `a&amp;lt;b` there and `a&lt;b` here), `known.yml` lists the cases |
| `max_tree_depth` | counted on gumbo's stack of open elements | each element's depth where it is inserted, void elements excepted | html5ever doesn't expose its stack; the two agree on ordinary nesting and can differ after the adoption agency moves elements |
| the limit on cloned formatting elements | in `HTML5` only | the same limit, counted with the sizes of gumbo's structs, and also for the HTML4 names and `in_context` | they use the same parser, and the clones take memory there too |
| bytes invalid in the encoding `HTML5.reencode` finds for a binary string | `Encoding::InvalidByteSequenceError` or `UndefinedConversionError` | U+FFFD | browsers read such pages; 14 of the 3107 crawled pages have one |
| parse error text | gumbo's, with line and column | html5ever's, with line only | different parsers; listed in `test/differential/known.yml` if compared |
| `Node#parse` / `in_context` | libxml2's HTML4 parser, even in HTML5 documents; libxml2's XML parser in XML documents | the HTML5 fragment parser with the document's quirks mode and `parse_noscript_content_as_text`, in the context of the nearest element, or in `body` where there is none or it is in a namespace the parser has no rules for; html5ever's errors, at most 100 a parse as libxml2 keeps; the XML parser in XML documents | one parser for HTML |
| `Node#parse` after errors with nothing parsed | parses again as a fragment without the context, in a new document | returns the empty NodeSet | the fallback emulates recovery for libxml2 < 2.13; the HTML5 parser always recovers |
| nodes `in_context` returns | unlinked, but each keeps its `previous_sibling` | unlinked from each other too | a stale link into nodes that aren't siblings |

## HTML4 names

| what | Nokogiri | lobzique | why |
|---|---|---|---|
| HTML4 names | libxml2's HTML4 parser and serializer | the HTML5 parser and serializer, with libxml2's encoding handling ([architecture](architecture.md#html4-names)); `HTML5::Node`'s overrides apply to any `HTML4::Document`, which parses and serializes `noscript` content as markup; no HTML 4.0 doctype is added to parsed documents; parse options are ignored; html5ever's errors, at most 100 a parse, after libxml2's encoding warnings and errors | [architecture](architecture.md#html4-names) |
| bytes invalid in an HTML4 document's encoding | raw in UTF-8 text, ISO-8859-1 in attributes; in an iconv encoding the parse stops | U+FFFD, and the parse goes on | the HTML5 parser takes only valid UTF-8; open, [#14](https://github.com/razumau/lobzique/issues/14) |
| HTML4 input decoders | libxml2's and iconv's: glibc's on Linux, which ignores punctuation in a name (`"utf-8"` is UTF-8), GNU libiconv's on macOS and Windows, which doesn't | Ruby's transcoders, with iconv's other names for them, looked up as glibc does; a name Ruby can't transcode from is unsupported, as is one of punctuation only (the locale's encoding in glibc) | the core has no transcoders; Rails apps run on Linux; a few East Asian characters map differently (`test/differential/known.yml`) |

## Serialization

| what | Nokogiri | lobzique | why |
|---|---|---|---|
| libxml2's HTML output of HTML documents | save options that ask for it along with XML | `NotImplementedError` | HTML documents use the HTML5 serializer |
| an element of an HTML document that was put in the XHTML namespace | written as an element that is not HTML: `<br></br>`, and the text of a `script` escaped | written as HTML | it is the same namespace |
| `to_html` in an XML document with `html` and `head` elements | adds a `Content-Type` `<meta>` to the document, or changes the one there, and then writes it | writes the same and leaves the document alone | writing shouldn't edit |
| output encodings for `to_xml` and `to_xhtml` | libxml2's encoding handlers and names; output stops at invalid UTF-8 | Ruby's transcoders and encoding names, with `&#NNN;` for characters the encoding lacks, as libxml2 writes them; invalid UTF-8 is replaced; a name Ruby doesn't know writes nothing, as one libxml2 doesn't know does | the core has no transcoders; names differ only outside the common ones |
| `native_write_to` writes | one `io.write` per 4 KB | one `io.write` | only an IO object that counts its calls can tell |

## XML parsing

| what | Nokogiri | lobzique | why |
|---|---|---|---|
| malformed XML | libxml2 reports the error, guesses at what was meant and goes on; `RECOVER` keeps the result | `STRICT` raises at the first fatal error, as do schemas. `RECOVER` goes on after those that real documents have, listed in [xml.md](xml.md#recovery), and gives libxml2's tree; after any other the tree so far is kept. Always in `errors`. Namespace errors aren't fatal in either | half a feed is worse than libxml2's guess at it |
| recovery that loses less than libxml2's | `]]>` in text drops the text before it; an invalid character reference ends an attribute's tag; `&amp;` in text is lost after an undeclared entity; a character that isn't allowed ends a CDATA section, comment or processing instruction, and is U+FFFD in an attribute; a repeated attribute is there twice | the text stays; the reference is dropped; the character is dropped everywhere; the first attribute stays | nothing relies on losing it, and two attributes with one name can't be written as XML |
| XML error messages, lines and columns | libxml2's | lobzique's, with libxml2's `code`, `domain` and `level` where one fits; the position is where the problem was found | different parsers |
| entities in XML | an `EntityReference` node without `NOENT`, with the entity's text in it; `NOENT` drops one that isn't loaded | declared entities are always expanded; one that is external, or that an unread part of the DTD may declare, is an empty `EntityReference` node, with `NOENT` too, and a warning in `errors`. In attribute values it is dropped, as in libxml2 | a tree without the entity's text would only surprise; nothing external is ever loaded, so a node is all there is to write back |
| limits on XML | expansion to 5 times the input read so far past 1 MB, 10 MB for a text, comment or CDATA section, 40 levels of entities, 256 levels of elements; `HUGE` lifts them | the same, but no limit on the length of a text; attribute defaults count as expansion; `HUGE` allows 2048 levels and changes nothing else | |
| attribute defaults in the internal subset | applied with `DTDATTR`, `xmlns` ones always | always applied | XML 1.0, 3.3.2 |
| the internal subset | nodes for its declarations, comments and processing instructions, which XPath finds; `to_xml` writes them anew | its source on the DTD node, written back as it was | nothing in the inventory reads declarations |
| XML in other encodings than UTF-8 and UTF-16 | libxml2's and iconv's decoders | Ruby's transcoders, with the names the HTML4 decoder takes ([architecture](architecture.md#html4-names)); bytes invalid in the encoding end the parse | as for HTML4; XML 1.0, 4.3.3 |
| XML parse options | libxml2's | `RECOVER`, `NOBLANKS` and `HUGE` are read. `NOBLANKS` drops white space next to a tag, comment or processing instruction, unless it is all an element has, is next to CDATA, was written as a reference, or `xml:space="preserve"` applies | [xml.md](xml.md) |
| XML parsed in the context of a document (`Document#parse`, `fragment` of a text node directly in one) | text outside of elements is lost: `x<b/>y` gives `<b/>` | the text stays | nothing relies on losing it |

## XML::Reader and XML::SAX

| what | Nokogiri | lobzique | why |
|---|---|---|---|
| `XML::Reader` input | the first 4 KB are read when the reader is made; an error that the IO raises is a `SyntaxError`, "Unknown IO error" | read 4 KB at a time from the first `read` on; the IO's error is raised, and reading can go on | the IO's error says more |
| `XML::Reader` errors | raised up to a chunk before the cursor gets to them, and by `attribute_hash` and `namespaces`, which parse the whole element | raised by the `read` that meets them, or by `outer_xml` of an element they are in | what comes before an error can be read |
| other `XML::Reader` differences | keeps CR LF in CDATA; `inner_xml` of a doctype has the comments in it; `base_uri` keeps dot segments of an absolute path; `state` is 3 once the input is read | LF; empty; removed; 3 at the end | XML 1.0, 2.11; RFC 3986 |
| `XML::SAX` errors | with `recovery`, or `RECOVER` for a `PushParser`, the calls go on after a fatal error | a fatal error is always the last call before `end_document` | as for malformed XML, above |
| entities in `XML::SAX` | without `replace_entities`, those in attributes stay references; with it, external ones are loaded | always expanded in attributes, and dropped there if not declared; never loaded | as for entities in XML, above |
| other `XML::SAX` differences | calls for the comments and processing instructions of the DTD; a warning for a relative namespace URI; `characters` for each reference in a text | none; none; a text comes whole unless it is long | the internal subset, above; handlers have to join text anyway |

## Canonical XML

| what | Nokogiri | lobzique | why |
|---|---|---|---|
| `Node#canonicalize` | Ruby: `Document#canonicalize` with a block that looks for the node among the ancestors of each node | native, on the subtree | the same output, without calls into Ruby and in linear time |
| the block of `Document#canonicalize` | called while libxml2 writes, for some nodes more than once, and with the document and `nil` | called before anything is written, once for each node, attribute and namespace in scope but `xmlns=""`; a node it adds is not in the output | no Ruby call while the arena is borrowed |
| canonical forms of node sets | the attributes of an omitted element, and namespaces that the block left out, count as written; `xmlns=""` on omitted elements; 1.1 looks for `xml:lang` and `xml:space` only up to the nearest written ancestor | the specifications: only what is written counts; none; all ancestors, as in 1.0 | Canonical XML 1.0 and 1.1, 2.3 and 2.4; Exclusive XML Canonicalization, 3 |
| line feeds in canonical forms | next to any comment or processing instruction before the first written element | only next to those outside the document element | Canonical XML 1.0, 2.3; shows when one is canonicalized alone |
| `xml:base` in Canonical XML 1.1 | an empty one is always dropped; `a/` and `..` join to `.`, `/a` and `..` to `/..` | dropped only as the result of a join; joined to nothing and to `/` | Canonical XML 1.1, 2.4 |
| namespace URIs that `canonicalize` refuses | relative ones and any that isn't a valid URI, such as an IRI | relative ones; the message says which | the specifications refuse only those |

## XML::Schema

| what | Nokogiri | lobzique | why |
|---|---|---|---|
| `XML::Schema`, schemas that raise | those libxml2 can't use | also those that break `cos-element-consistent`, `cos-nonambig`, `ct-props-correct.5` (two attributes of type `ID`) or the limits of a restriction (facets that contradict inherited ones, an attribute wildcard that allows more), that aren't well-formed, or that import a file that can't be read. Neither checks that the content model of a restriction allows no more than that of its base (`cos-particle-restrict`) | a schema that isn't what its author wrote shouldn't decide what is valid |
| `XML::Schema`, `xml.xsd` and `xlink.xsd` | an import from w3.org is skipped, and then references to `xml:lang` raise | the core has a schema for each | nothing is loaded from the network, so it is this or an error |
| `XML::Schema`, base64Binary | characters outside the alphabet are skipped | an error | XSD 1.0, 3.2.16 |
| `XML::Schema`, anyURI | checked by RFC 2396 | any text | XSD 1.0, 3.2.17 |
| `XML::Schema`, names in values (`ID`, `NCName`) | the characters of XML 1.0, fourth edition | the fifth edition's | as in the parser |
| `XML::Schema`, white space | an error around a `dateTime` in an attribute, and in a CDATA section between elements | allowed | XSD 1.0, 3.2.7; a CDATA section is only a way to write characters |
| `XML::Schema`, `xsi:nil` on an element without a declaration | any value | a boolean | XSD 1.0 declares the attribute |
| `XML::Schema`, `IDREF` | any name | the name has to be an `ID` in the document | XSD 1.0, `cvc-id.1` |
| `XML::Schema`, extending an `all` with attributes only | raises | allowed: the content stays that of the base | XSD 1.0, 3.4.2 |
| `XML::Schema`, duplicate `ID`s | an error in attributes; not looked for in elements | an error in both | XSD 1.0, `cvc-id.2` |
| `XML::Schema`, other values | an empty `NMTOKENS`, the float `1e` and `NaN` within bounds are valid; an empty attribute matches any fixed value | errors | XSD 1.0, 3.2.4, 3.3.5; `cvc-au` |
| `XML::Schema`, a field of `key` or `unique` that is nilled or an empty list | an internal error, "No precomputed value available" | no value; an empty value | XSD 1.0, 3.11.4 |
| `XML::Schema`, fixed values | compared as text, so `1.0` isn't `1` | compared as values | XSD 1.0, `cvc-elt.5.2.2.2.2` and `cvc-au` |
| `XML::Schema`, years and durations | any that fit in its numbers | up to 11 digits in each part; more is an error | the sums can't overflow |
| errors of `Schema#validate` | all of them | the first 1,000. `line`, `code`, `path` and most messages are the same | a document that is sent to be rejected shouldn't cost more |
