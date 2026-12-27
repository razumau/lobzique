# Architecture

Nokogiri is a Ruby library on top of a small native core: its C extension
wraps libxml2 and gumbo, and everything users and gems build on (coercing
strings into nodes, fragment parsing rules, serialization options, the
decorator hooks Loofah uses) is Ruby. lobzique keeps that shape and replaces
only the native core. The Ruby layer is Nokogiri's own code, ported file by
file. The native methods it calls have Nokogiri's names and signatures. Under
them is a Rust engine instead of libxml2.

This is a rule, not a starting point. Nothing is designed as lobzique's own
API with Nokogiri's names aliased onto it. When Nokogiri's code and ours
differ, the difference is listed below, with the reason.

```
lib/lobzique/**            Nokogiri's Ruby layer        ← lib/nokogiri/**
ext/lobzique/src/**        Nokogiri's native methods    ← ext/nokogiri/*.c
crates/lobzique-core       the engine                   ← libxml2 + gumbo
```

`lib/lobzique/xml/node.rb` and `ext/lobzique/src/xml/node.rs` are the Ruby
and native halves of `XML::Node`. Every class follows the same path scheme.

## Ruby layer

**Port rule.**
- Each file in `lib/lobzique/` adapts the Nokogiri file of the same path and
  says so in its header (`LICENSE-NOKOGIRI.md` has Nokogiri's MIT notice).
- A method of an in-scope class comes over once the native methods it calls
  exist. That covers every such method, not just the inventory's contract
  entries, because gems reach Nokogiri methods through each other.
- A method is left out only when it needs something out of scope: XInclude,
  XSLT, the declarations of a DTD. On the facade it raises
  `NotImplementedError` (`facade/lib/nokogiri/unsupported.rb`).
- JRuby branches are dropped.

**Departures are marked.** Every change to ported code has a comment starting
with `# lobzique:`. `grep -rn "lobzique:" lib` lists everything to recheck
when the Nokogiri version in `Gemfile.lock` moves.

**Not ported to Ruby.**
- `css/parser`, `tokenizer`, `xpath_visitor` and `css/node`: ported to the
  core instead (`css`), so `Searchable` gets a compiled `CSS::Selector`
  where Nokogiri gets an XPath string.
- XSLT and RelaxNG.

### HTML4 names (`lib/lobzique/html4`)

The HTML4 names parse with the HTML5 parser but decode their input as
libxml2 2.13 does (plan.md decision 3), so `document.encoding` and the
text are what Nokogiri gives. `HTML4::Document.parse` is Nokogiri's;
`read_memory` and `read_io`, native in Nokogiri, are Ruby here and call
`EncodingReader.decode`, which follows libxml2's source:

- a given encoding (or a Ruby string's tag, or what
  `EncodingReader.detect_encoding` finds) decodes the input; a built-in
  libxml2 decoder's name becomes `document.encoding` canonicalized,
  any other as written; an unsupported one is a warning, and the guess
  follows;
- with none: a BOM; UTF-8 for input starting `<?xm`; the first supported
  `<meta>` declaration before any non-ASCII byte, with the last one
  declared as `document.encoding` (`htmlCheckMeta`); else at the first
  non-ASCII byte a raw search for `HTTP-EQUIV`…`CHARSET=`, within what an
  IO has buffered (`htmlFindEncoding`); else ISO-8859-1;
- decoding takes off one byte order mark, so the HTML5 parser, which would
  drop another, keeps a leading U+FEFF (`keep_bom`).

`detect_encoding` and the `<meta>` rule read `<meta>` elements from an
extra HTML5 parse of the input as ISO-8859-1, where Nokogiri runs libxml2's
SAX parser. Only binary strings and IO without an encoding get there, and
only input containing `<meta`. `script/differential --mode html4` compares
`encoding` and the decoded text with Nokogiri on the fixtures and the crawl.

Fragments parse with the HTML5 fragment parser, in `body` or in the context
given; `HTML4::Document#fragment` passes none, where Nokogiri passes the
root, whose HTML5 context would wrap the input in a `body`. Nokogiri parses
a fragment after markup, so a byte order mark in it is text, as it is in
`Node#parse` in any document.

**Facade-safe.**
- Code inside `module Lobzique` refers to constants relatively or through
  `Lobzique`.
- Messages are built from classes (`"must be a #{XML::Node}"`), never from a
  literal root name.
- So a facade that sets `Lobzique = Nokogiri` gets `Nokogiri::…` in every
  message (plan.md decision 1).

### Sanitizer vendor (`lib/lobzique/sanitizer`)

`require "lobzique/sanitizer"`, not loaded by `require "lobzique"`
(plan.md phase 3). It ports from Loofah only what names Nokogiri's classes:
- `Document` and `DocumentFragment`, subclasses of lobzique's HTML5 ones,
  with Loofah's decorators, fragment parsing and serialization
  (`concerns.rb`);
- `scrub!` for nodes, node sets, fragments and documents, whose `case`
  names lobzique's classes;
- the `:escape` and `:newline_block_elements` scrubbers, which build text
  nodes with `Nokogiri::XML::Text.new`.

Everything else is Loofah's and rails-html-sanitizer's code, unchanged:
the scrubbers, `Loofah::HTML5::Scrub` and the sanitizer concerns, which
`FullSanitizer`, `LinkSanitizer` and `SafeListSanitizer` include with
lobzique's parser in place of Loofah's. `SafeListSanitizer.allowed_tags`
and `allowed_attributes` are `Rails::HTML5::SafeListSanitizer`'s, read and
written through, so lists an app edits on Rails' class apply. Ported files name their Loofah
source, and changes carry `# lobzique:` comments, as in the rest of `lib/`.

One addition of lobzique's own: `scrub!` escapes the text of raw-text
elements (`style`, `xmp`, …) inside a `select` (`EscapeRawTextInSelect`). html5ever keeps them there, following the
standard's customizable select; browsers on the older rules ignore their
tags and would parse the text as markup.

### Action Text seam (`lib/lobzique/action_text.rb`)

`require "lobzique/action_text"`, not loaded by `require "lobzique"`
(plan.md phase 4). It sets the instance variables that memoize
`ActionText.html_document_class` and `html_document_fragment_class` to
lobzique's HTML5 classes, and prepends a `Fragment.wrap` that takes a
lobzique fragment as it is; Action Text's own checks for
`Nokogiri::XML::DocumentFragment` and would parse the fragment's HTML
again. The rest of Action Text runs unchanged on lobzique nodes.

### rails-dom-testing seam (`lib/lobzique/rails_dom_testing.rb`)

`require "lobzique/rails_dom_testing"`, not loaded by `require "lobzique"`
(plan.md phase 4). Three prepended methods:
- `Rails::Dom::Testing.html_document` and `html_document_fragment` give
  lobzique's HTML5 classes where rails-dom-testing's own choice is
  Nokogiri's, so its version checks and errors are its own and `:html4`
  stays on Nokogiri (decision 3);
- `SelectorAssertions#nodeset` wraps a lobzique node in lobzique's
  `NodeSet`;
- `HTMLSelector#filter`, ported from rails-dom-testing 2.3.0, builds
  lobzique's `NodeSet` for lobzique matches. It is private and changed in
  2.3.0, so the seam accepts only 2.3.x.

Nokogiri objects take rails-dom-testing's code in all three.

### The nokogiri facade (`facade/`)

A separate gem named `nokogiri` (plan.md phase 5), never pushed to
RubyGems. `facade/lib/nokogiri.rb` defines `module Nokogiri`, sets
`Lobzique = Nokogiri` and then requires lobzique, which reopens that module,
so every class reports `Nokogiri::…`. What Nokogiri's extension defines and
lobzique's doesn't, the libxml2 constants that `version/info.rb` reads, is in
`facade/lib/nokogiri/extension.rb`. Ported files follow the rest of `lib/`:
Nokogiri's path, a header naming it, `# lobzique:` on changes.

On the facade nothing at boot says that Nokogiri isn't there, so what
lobzique leaves out fails loudly at the first call:
`facade/lib/nokogiri/unsupported.rb` defines Nokogiri's entry points to
RELAX NG, HTML SAX, XSLT, the CSS syntax tree and Slop
(`XML::RelaxNG()`, `CSS.parse`, …) to raise `NotImplementedError`,
and makes their constants (`HTML4::SAX`, `XSLT`, …) raise `NameError`
from `const_missing`, both naming the facade and pointing to seam mode.
`const_missing` keeps `defined?` false for them. `Nokogiri.parse`, `make`
and `Nokogiri()` are ported in `facade/lib/nokogiri.rb`, so HTML input
works, and so does XML input.

One patch to Loofah, which otherwise runs unchanged:
`facade/lib/nokogiri/loofah.rb` prepends to `Loofah::ScrubBehavior::Node` the
`EscapeRawTextInSelect` step that `Lobzique::Sanitizer`'s `scrub!` ends with.
The step is idempotent, so it needs no guard against Loofah's fragments
scrubbing each child. Loofah requires nokogiri before it defines anything,
so one `const_added` hook on `Object` waits for `Loofah`, opens the module
ahead of Loofah and removes itself.

Its tests run in their own bundle (`test/facade/Gemfile`, `rake
test:facade`), with no real Nokogiri to compare against: the facade's own,
and Loofah's, rails-html-sanitizer's and rails-dom-testing's suites from
`test/fixtures` as they are, with what's left out listed with a reason.

## Native boundary (`ext/lobzique`)

The extension defines the classes and methods that Nokogiri's C extension
defines, with the same names, arity and visibility. The ported Ruby then
calls `add_child_node`, `native_content=`, `html_standard_serialize` or
`DocumentFragment.native_new` exactly as Nokogiri's does. Each native method
converts arguments, makes one call into the core and wraps the result. Logic
that isn't conversion belongs in the core.

`lib.rs` defines the module tree and the native classes in the order of
Nokogiri's `Init_nokogiri`. The Ruby files then reopen them. Pure-Ruby
classes, such as the syntax errors, `SaveOptions` and `NodeSet`, are defined
only in Ruby; their native files (`xml/syntax_error.rs`, `xml/node_set.rs`)
only build instances.

### Node objects

Every node object, documents included, wraps the same Rust struct
(`xml/node.rs`):

```rust
struct Node {
    document: Cell<Option<Opaque<Obj<Node>>>>, // the Ruby document object
    id: Cell<Option<NodeId>>,                  // index in that document's arena
    owned: OnceCell<Box<Owned>>,               // set only on the document itself
}

struct Owned {
    arena: RefCell<dom::Document>,     // every node of the document
    cache: Cell<Option<Opaque<RArray>>>, // node objects by node id
    namespaces: Cell<Option<Opaque<RHash>>>, // Namespace objects by prefix and URI
}
```

A node is its document plus an id. A document is the node that owns the
arena and the node cache, which is how `Document < Node` works with a
single data type. `Owned` is boxed so that other nodes pay one pointer for
it, not its size. `document` and `id` are cells because a node moved into
another document is repointed, as in Nokogiri.

What Nokogiri guarantees, and how lobzique keeps it:

- **One object per node.**
  - The document's node cache (Nokogiri's `@node_cache`) is a Ruby Array
    indexed by node id. It is a field, not an instance variable, so a
    lookup is an Array read.
  - `wrap` returns the cached object, or creates one whose class follows the
    node type, using Nokogiri's table.
  - So `equal?`, Hash keys, instance variables and `extend`ed modules all
    survive.
  - The document marks the Array, and Ruby marks what is in it.
- **Decorators.** Every new node object goes through `Document#decorate`, so
  Loofah's `decorators(XML::Node) << ScrubBehavior::Node` applies everywhere.
  `wrap` never calls `initialize`.
- **Constructors behave as in Nokogiri:**

  | call | what runs |
  |---|---|
  | `Node.new`, `Text.new`, `Comment.new`, `CDATA.new` | native: create, wrap (decorates), `initialize(*args, &block)`, then yield |
  | `Document.new(*args)` | native: new arena and node cache, `@decorators`/`@errors`, then `initialize(*args)` |
  | `HTML4::Document.new` | same, starting with the HTML 4.0 doctype libxml2's `htmlNewDoc` adds; `HTML5::Document.new` inherits it |
  | `DocumentFragment.new(doc, …)` | Ruby: `native_new(doc)` (wrapped, decorated), then `initialize(doc, …)` |
  | parsing | native: the arena is wrapped as the receiving class, then `initialize` runs with no arguments |

  Subclasses that override `initialize`, like Loofah's documents and
  fragments, therefore see the same calls they see under Nokogiri.
- **Moving to another document.** The node is copied into the new
  document and its object repointed at the copy. The original keeps its
  cache slot, so its old descendants, which keep their objects, still get
  the moved object from `parent`, as in Nokogiri
  (`test_a_node_moved_to_another_document`). The copy gets an object of
  its own, which the native method returns.
- **Reparenting text.** A text node is always copied, as Nokogiri copies
  it before libxml2 can merge it, and the original loses its cache slot.
  If the copy merges into neighboring text, the object is pointed at the
  node it merged into, which keeps its own object; both are `==`.
- **Copies.** `dup` and `clone` run `Object#dup`/`#clone`, so the copy
  gets the original's instance variables (and, for `clone`, singleton
  modules), then native `initialize_copy_with_args` fills in the copied
  node, caches and decorates it. `Document#dup` copies the arena's tree
  into a new one, with a new node cache; instance variables,
  `@decorators` and `@errors` included, are shared, as in Nokogiri.
- **Lifetime.**
  - A node object marks its document, and the document owns every node it
    ever created. Unlinked nodes stay valid until the document is collected.
  - Nokogiri retains as much: it pins every node it unlinks
    (`noko_xml_document_pin_node`) until the document is freed, and its
    `@node_cache` holds every object it wrapped. So a document that is kept
    and edited grows with each node its edits create, about 100 bytes plus
    content here, under either library. The one exception is a text copy
    merged into its neighbor, which libxml2 frees; here it stays as an
    empty slot.
  - The `document` reference is marked movable and updated in `compact`.
  - A document reports its arena's heap size, unlinked nodes included, to
    `ObjectSpace.memsize_of`. Nokogiri's counts only the linked tree.

### Memory model

Four rules cover every native method.

1. **Ruby's GC is the only owner.** A document object owns its arena, which
   is Rust memory freed with the object, and its node cache. Every other
   node object is a document reference and an id, and owns nothing. A node
   object marks its document; the document marks its cache. Nothing in the
   arena points at a Ruby object, and no Ruby object points into the arena.
   - Node objects are write-barrier protected, so a minor GC doesn't mark
     every node object of every live document. The two Ruby references are
     stored in two places, `Node::complete_document` and `Node::repoint`,
     which tell the GC.
2. **Data crosses the boundary by copy.** Nodes cross as ids. A string
   argument is copied into a `Vec<u8>` before the arena is touched
   (`support::c_string`), and a string result is copied out of the arena
   and then into a new Ruby String. Rust never holds a pointer into a Ruby
   string. Attribute reads cost the same as Nokogiri's this way, so
   borrowing would buy nothing.
   - Strings are taken as Nokogiri hands them to libxml2
     (`StringValueCStr`): converted with `to_str`, refused if they contain
     a NUL character, and stored as bytes without transcoding. They come
     back tagged UTF-8, valid or not.
3. **A borrow lasts one closure, with no Ruby inside it.** A native method
   converts its arguments, runs a closure on the arena
   (`with_arena`/`with_arena_mut`), and wraps the result. The arena's
   `RefCell` is borrowed only inside the closure. Decorators, `initialize`,
   blocks and handlers run before or after it.
   - The closure must be `Send`, which `&Ruby` and `Value` aren't, so it
     can't take a Ruby object in or hand one out.
   - The lints in `lib.rs` and `ext/lobzique/clippy.toml` close the known
     ways around that (raw rb-sys calls, calls that fetch a Ruby handle
     themselves). They are a list, not a proof.
   - The backstop is `try_borrow`: a call that did reach a borrowed
     document would raise `RuntimeError: document is in use by a native
     call`, with no panic and nothing corrupted. The Ruby fuzzer looks for
     it.
   - The cost: custom XPath and CSS functions can't run during an
     evaluation, so `XPathContext#evaluate` runs them between rounds
     (Departures). If a handler edits the document, the next round sees the
     edited tree with the answers already given. Ids stay valid, so the
     result may be stale but nothing is unsafe.
4. **The GVL is always held.** Ruby switches threads only where Ruby code
   runs, which rule 3 keeps outside borrows, so another thread sees a
   document before or after a native call, never during one.
   - Parsing is the one long call. The parser builds a document of its own,
     64 KB of input at a time (`DocumentParser`, `FragmentParser`), and
     between chunks the extension lets Ruby handle interrupts and switch
     threads, as it does between Ruby calls (`support::check_interrupts`).
     So `Timeout` and `Thread#raise` stop a long parse, and other threads
     get their time slices. No borrow is held meanwhile. A fragment's nodes
     reach the target document after the parse, under a borrow taken then,
     in whatever document the fragment or context node is in by that time.

Most of a call's cost is the crossing itself: the method dispatch, the type
check on the receiver, and a Ruby object per node returned. So crossings are
kept few: one native call per ported Nokogiri method, a node object made
once and then read from the cache, and whole results (`children`, a search)
returned in one call.

### Ractors and panics

- **Ractors.** Not supported, as in Nokogiri: the extension isn't declared
  Ractor-safe, so native methods raise `Ractor::UnsafeError` outside the
  main Ractor, and node types aren't `frozen_shareable`, so
  `Ractor.make_shareable` raises.
- **Panics** are bugs (the fuzzers look for them). magnus turns one in a
  native method into `fatal`: it can't be rescued, `ensure` and `at_exit`
  run, and the process exits. Unwinding releases the arena's borrow but
  can leave the arena half-edited; the core has no `unsafe`, so later
  calls can give wrong answers or panic again, not corrupt memory. A panic
  in `mark`, `free`, `size` or `compact` is an `rb_bug` crash.

### Other native classes

| class | role | Nokogiri counterpart |
|---|---|---|
| `Lobzique::Html5ever` | `parse(input, url, klass, **limits)`, `fragment(fragment, input, context, **limits)` and the `DEFAULT_MAX_*` limits | `Nokogiri::Gumbo` |
| `XML::Namespace` | a node's namespace: `prefix`, `href` | same |
| `XML::XPathContext` | `new(node)`, `node=`, `register_ns`, `register_variable`, `evaluate(path, handler)`: a `CSS::Selector` or an XPath string | same |
| `XML::Reader` | `from_memory`, `from_io` and the cursor's methods. It wraps the core's `xml::Reader` in a `RefCell` borrowed as an arena is (memory model, rule 3) | same |
| `XML::SAX::ParserContext`, `XML::SAX::PushParser` | `native_io`, `native_memory`, `native_file` and `parse_with`; `native_write`. Each wraps the core's `xml::SaxParser` in a `RefCell`, borrowed to find one event and free while the handler gets it | same |
| `XML::SAX::Parser` | `initialize_native`, which does nothing; `xml/sax/parser.rs` has the calls to the `SAX::Document` | the C struct with the callbacks |
| `XML::Schema` | `from_document`, `validate_document` and `validate_file`. It wraps the core's `xml::Schema`, which nothing changes after it is compiled | same |
| `CSS::Selector` | `new(rule, prefixes:, doctype:, namespaces:, builtins:, first:)`: a selector list compiled for the implied XPath contexts of the searching class, as Nokogiri's `XPathVisitor` is configured | none; Nokogiri translates CSS into XPath strings |
| `CSS::Parser` | `xpath_for(selector, visitor)`: the XPath strings for a selector list, reading the visitor's `builtins`, `doctype`, `prefix` and `namespaces` | a Ruby class (racc), same method |

## Core (`crates/lobzique-core`)

**Constraints.**
- No Ruby: magnus and rb-sys are not dependencies, so Miri, ASan and the
  fuzzers run the core alone.
- `#![forbid(unsafe_code)]`.
- Tree building, traversal, serialization and drop are iterative, so input
  depth can't overflow the stack.

**Naming.** The core uses Rust names for DOM concepts (`append_child`,
`descendants`). Its operations are the ones Nokogiri's primitives need, so
each native method stays a single call. For example, reparenting with
Nokogiri's copy-and-merge rules is one core operation. The ext does not
assemble it.

| module | holds |
|---|---|
| `dom` | `Document`, an arena of nodes addressed by `NodeId`; `NodeType` numbered as libxml2 numbers node types; `tree` (linking, unlinking, iterators, libxml2's sibling walks and document order); `attribute` (lookup by name, as each libxml2 reader does it); `namespace` (namespaces, definitions and scopes); `path` (`xmlGetNodePath`); `check` (invariants for tests and fuzzing) |
| `dom::reparent` | Nokogiri's `reparent_node_with` over libxml2 2.13: hierarchy checks, copying text and cross-document nodes, merging adjacent text (`xmlAddChild` and `replace` only), `relink_namespace` |
| `dom::copy` | `xmlDocCopyNode` at Nokogiri's three `dup` levels, `xmlCopyDoc`; a copy defines the foreign namespaces it uses on its root |
| `dom::text` | content, `native_content=` (`xmlNodeSetContent`); `blank?`, `encode_special_chars` |
| `html5::parse` | html5ever `TreeSink` into the arena: documents, fragments with a context node (appended to a fragment, or unlinked for `in_context`, whose context the core finds from the node; a fragment is parsed in a scratch document and copied in), a chunk of input at a time (`DocumentParser`, `FragmentParser`), `max_tree_depth`/`max_attributes` and gumbo's limit on cloned formatting elements, quirks mode, errors; adjacent text in one node, as gumbo collects it |
| `html5::serialize` | `html_standard_serialize`, byte for byte with Nokogiri::HTML5 |
| `xml::input`, `xml::tokenizer`, `xml::lookup`, `xml::dtd` | the XML parser (docs/xml.md): encoding detection and decoding, a pull parser that checks well-formedness and namespaces and expands entities, the search for the end of markup in input that comes in pieces, the internal subset |
| `xml::parse` | the tokenizer's events into the arena, a chunk at a time: documents (`DocumentParser`) and content in the scope of a node (`FragmentParser`, in a scratch document) |
| `xml::events` | the tokenizer's events for `xml::parse` and `xml::reader`, without the white space `NOBLANKS` drops |
| `xml::reader` | `XML::Reader`'s cursor: the open elements and the current event. `outer_xml` and `inner_xml` queue the events of the current element, which the cursor reads later |
| `xml::sax` | `XML::SAX`'s events: the tokenizer's, with the names of end tags, and errors among them |
| `xml::serialize` | `native_write_to`: libxml2's `xmlSaveTree` for XML and XHTML output, with its escaping, formatting, XHTML 1.0 appendix C rules and encoding switch; the binding transcodes the result |
| `xml::html` | `native_write_to` for `to_html` in XML documents: libxml2's `htmlNodeDumpFormatOutput`, with its formatting, URI escaping, `Content-Type` `<meta>` and named entities where no encoding is known |
| `xml::c14n` | `canonicalize`: Canonical XML 1.0 and 1.1 and Exclusive XML Canonicalization 1.0, of a document, a subtree or a node set |
| `xml::schema` | `XML::Schema`, XSD 1.0 on the arena: `source` (the schema's documents, with the local files it includes and imports), `syntax` (the schema for schemas as a table), `compile` (documents to `components`, which refer to each other by index), `content` (content models as automata with counters), `value`, `simple` and `pattern` (built-in types, facets, regular expressions matched in linear time over `unicode`, which `script/generate_unicode_tables` generates), `identity` (`unique`, `key`, `keyref`) and `validate` (the walk over a document, without recursion). docs/xml.md, "Decision: XSD", has the reasons |
| `css` | Nokogiri's CSS front end, ported: `tokenizer` (rex rules in order), `parser` (racc's parse loop over `tables`, which `script/generate_css_tables` generates from Nokogiri's parser, and the grammar's actions), `translate` (`XPathVisitor`, building `xpath` trees where it writes strings) and `write` (`XPathVisitor` again, writing the strings, for `CSS.xpath_for`) |
| `xpath` | `ast` (expressions as trees, operators of one precedence as lists), `eval` (libxml2's evaluation: XPath 1.0 values, comparisons and functions, node sets in document order, positions per step, libxml2's evaluation errors, custom calls answered in rounds), `parse` (XPath strings read as libxml2 reads them, with its error codes); `XML::XPathContext` errors |
| `work` | a count of nodes read, bytes escaped and parser calls, kept only under `cfg(fuzzing)`, so `html5_scaling` can check that work grows linearly |

**Names.**
- Elements and attributes use html5ever's `QualName`, shared by the parser
  and the XPath engine, so names are UTF-8. Everything else (text,
  attribute values, doctype fields) is bytes.
- HTML elements are in the HTML namespace, following the HTML standard.
  `Node#namespace` shows that namespace as `nil`, as Nokogiri does.
- A parse defines each foreign namespace it uses on the top-level element
  above it (the `html` element of a document), as gumbo's binding does. So
  `namespaces` and prefixed lookups with `[]` answer as in Nokogiri.
- In an XML document a name has the prefix it was written with, and elements
  the definitions they were written with. XHTML elements show their
  namespace. A node copied from an HTML document gets gumbo's prefixes.
- An element made with `Node.new` takes the document's namespace: HTML in
  HTML documents, none in XML documents.
- In an HTML document an `svg` or `math` element without a prefix is shown with
  gumbo's, as the parser made it. One that `create_element`, `namespace=` or a
  copy from an XML document put in a default namespace has the empty prefix,
  which stands for none.

## Departures from Nokogiri

| what | Nokogiri | lobzique | why |
|---|---|---|---|
| `NodeSet` storage | C methods over libxml2's `xmlNodeSet` | the same methods in Ruby over an Array (`xml/node_set.rb`); native results come through `NodeSet.wrap`, Nokogiri's `noko_xml_node_set_wrap` | nothing native is needed, and Ruby's GC already handles an Array |
| attribute values | text node children of the `Attr` node | bytes on the `Attr` node, which has no children; reparenting into an attribute raises "cannot reparent" | nothing in the contract reads an attribute's children; one fewer node per attribute |
| cycles | `reparent_node_with` raises after libxml2 has linked the cycle, leaving both nodes out of the document | raises the same error before changing anything | a corrupt tree helps nobody |
| a node put next to itself, or next to a node with no parent | `reparent_node_with` unlinks the node, then raises "Could not reparent node" | raises the same error before changing anything | as for cycles |
| a NodeSet after text is reparented | holds the original libxml2 node, which gets a new object, unlinked | holds the object, now pointing at the copy in the tree | a NodeSet holds objects, not nodes (`NodeSet` storage above) |
| `native_content=` with an entity reference other than the predefined five | an entity reference node, which `to_html` can't serialize | text, as written | no entity reference nodes; `content=` escapes `&`, so only a direct call reaches this |
| names, prefixes and namespace URIs that aren't UTF-8 | kept as bytes | `ArgumentError` | they are atoms shared with the parser and XPath engine; only callers of `Node.new`, `add_namespace_definition` and the like can give one |
| CSS | Ruby parser → XPath string → libxml2 | the same parser and visitor in the core, building an XPath tree (`CSS::Selector`) that the core evaluates as libxml2 would; `Searchable#extract_params` takes a `CSS::Selector` for a query, not a handler | searching skips writing an XPath string and parsing it again; the tree also knows which CSS rule to quote in errors |
| `CSS.xpath_for` | `CSS::Parser` builds `CSS::Node`s, which an `XPathVisitor` walks; a subclass or any object with `accept` and `prefix` can write something else | the core parses and writes the strings; `XPathVisitor` only holds the configuration, and `CSS::Parser` has only `xpath_for`. No `CSS.parse`, `CSS::Node` or `CSS::Tokenizer` | one CSS parser, the core's; the callers in the inventory (the xpath gem) pass a selector and nothing else |
| a `CSS::Node` pasted into XPath (`a:eq(@b)`) | `#<Nokogiri::CSS::Node:0x…>`, with the object's address | `#<Nokogiri::CSS::Node>` | there is no object; neither is XPath |
| XPath's `namespace` axis | `XML::Namespace` objects in node sets | `XPath::UnsupportedError` (a `SyntaxError`, code 1207) | nothing in the inventory uses it (decision 2) |
| XPath nesting | unlimited | predicates, parentheses and argument lists at most 32 deep, else `XPath::UnsupportedError` | as for CSS: each level costs stack to parse and evaluate |
| XPath `id()` | libxml2's ID table: each `id` attribute (and `name` on `a`) as it was set, the first kept, unlinked nodes included | the first element with the ID in document order, in the document and then in the context node's tree | no ID table; the same for parsed documents |
| prefixes in XPath node tests | resolved when libxml2 reaches the step | all resolved before evaluating | differs only for a step never reached, which then raises 1219 |
| custom pseudo-class handlers | called per node from inside XPath evaluation | called per node with the same arguments, but in rounds between evaluations: an evaluation that reaches an unanswered call counts it as an empty node set and notes it, the noted calls run with the arena released, and evaluation starts again until none are left | no Ruby call while the arena is borrowed; a handler may run for a few nodes Nokogiri wouldn't call it for, and runs once per node and arguments at a call site where Nokogiri may repeat it, which only side effects can tell. A call's error (no such method, `nil` returned) is raised only where an evaluation with every answer reaches it |
| errors in the visitor | `Racc::ParseError` (`:nth-child(2x)`), `NoMethodError` (`:foo(2n)`) | `CSS::SyntaxError` | the core has no Ruby errors to raise |
| `XPath::SyntaxError` text | quotes the XPath Nokogiri built, in the message and `str1` | quotes the CSS rule; class, domain and level as Nokogiri's | there is no XPath string |
| `XPath::SyntaxError` code for the XPath CSS becomes, when libxml2 can't parse it | the parse error libxml2 hits first: 1221 char out of XML range (`[x=a\b]`), 1206 invalid predicate (`[a\0]`), 1207 invalid expression, … | always 1207, "Invalid expression" | the translator knows the XPath is invalid, not where libxml2's parser would stop; codes for evaluation errors (1209, 1219, 1223) match |
| undefined namespace prefix | raised when libxml2 reaches the step | raised before evaluating | the same unless the step is never reached |
| nested parentheses in CSS | unlimited | at most 32 deep, else `CSS::SyntaxError` | the tree is recursive to translate and evaluate, about 4 KB of stack a level; real selectors nest two or three deep |
| CSS on HTML4 documents | names without a prefix match elements in no namespace, which is every element of an HTML4 parse | they match in any namespace, as in HTML5 documents | HTML4 names parse as HTML5 (decision 3), so `svg` has a namespace |
| HTML4 names | libxml2's HTML4 parser and serializer | the HTML5 parser and serializer, with libxml2's encoding handling (HTML4 names, above); `HTML5::Node`'s overrides apply to any `HTML4::Document`, which parses and serializes `noscript` content as markup; no HTML 4.0 doctype is added to parsed documents; parse options are ignored; html5ever's errors, at most 100 a parse, after libxml2's encoding warnings and errors | decision 3 |
| bytes invalid in an HTML4 document's encoding | raw in UTF-8 text, ISO-8859-1 in attributes; in an iconv encoding the parse stops | U+FFFD, and the parse goes on | the HTML5 parser takes only valid UTF-8; open, `docs/html4-invalid-bytes.md` |
| HTML4 input decoders | libxml2's and iconv's: glibc's on Linux, which ignores punctuation in a name (`"utf-8"` is UTF-8), GNU libiconv's on macOS and Windows, which doesn't | Ruby's transcoders, with iconv's other names for them, looked up as glibc does; a name Ruby can't transcode from is unsupported, as is one of punctuation only (the locale's encoding in glibc) | the core has no transcoders; Rails apps run on Linux; a few East Asian characters map differently (`test/differential/known.yml`) |
| `Node#parse` / `in_context` | libxml2's HTML4 parser, even in HTML5 documents; libxml2's XML parser in XML documents | the HTML5 fragment parser with the document's quirks mode and `parse_noscript_content_as_text`, in the context of the nearest element, or in `body` where there is none or it is in a namespace the parser has no rules for; html5ever's errors, at most 100 a parse as libxml2 keeps; the XML parser in XML documents | one parser for HTML |
| `Node#parse` after errors with nothing parsed | parses again as a fragment without the context, in a new document | returns the empty NodeSet | the fallback emulates recovery for libxml2 < 2.13; the HTML5 parser always recovers |
| XML parsed in the context of a document (`Document#parse`, `fragment` of a text node directly in one) | text outside of elements is lost: `x<b/>y` gives `<b/>` | the text stays | nothing relies on losing it |
| nodes `in_context` returns | unlinked, but each keeps its `previous_sibling` | unlinked from each other too | a stale link into nodes that aren't siblings |
| parse error text | gumbo's, with line and column | html5ever's, with line only | different parsers; listed in `test/differential/known.yml` if compared |
| libxml2's HTML output of HTML documents | save options that ask for it along with XML | `NotImplementedError` | HTML documents use the HTML5 serializer (decision 3) |
| `to_html` in an XML document with `html` and `head` elements | adds a `Content-Type` `<meta>` to the document, or changes the one there, and then writes it | writes the same and leaves the document alone | writing shouldn't edit |
| output encodings for `to_xml` and `to_xhtml` | libxml2's encoding handlers and names; output stops at invalid UTF-8 | Ruby's transcoders and encoding names, with `&#NNN;` for characters the encoding lacks, as libxml2 writes them; invalid UTF-8 is replaced; a name Ruby doesn't know writes nothing, as one libxml2 doesn't know does | the core has no transcoders; names differ only outside the common ones |
| `native_write_to` writes | one `io.write` per 4 KB | one `io.write` | only an IO object that counts its calls can tell |
| CDATA sections in SVG and MathML | a CDATA node, which also takes in the text next to the section; `to_html` writes it raw, so `&lt;img&gt;` beside a section is written as `<img>` | text, as in the HTML standard; the parser makes no CDATA nodes | the output parses back as the tree it came from; sanitized output differs from Rails::HTML5's, which has Loofah's escaping of CDATA on top (`<![CDATA[a<b]]>` is `a&amp;lt;b` there and `a&lt;b` here), `known.yml` lists the cases |
| bytes invalid in the encoding `HTML5.reencode` finds for a binary string | `Encoding::InvalidByteSequenceError` or `UndefinedConversionError` | U+FFFD | browsers read such pages; 14 of the 3107 crawled pages have one |
| `//` from a fragment, before a step with predicates | `.//p[@id]` skips the fragment's children, though `.//p` finds them: libxml2's `node()` doesn't pass a fragment, and `descendant-or-self::node()/child::p` becomes `descendant::p` only without predicates | `descendant-or-self::node()` with a step after it goes on from a fragment, so both find them; the fragment itself is still in no node set but `.` | a predicate shouldn't lose nodes; only adds nodes to what Nokogiri finds |
| `<select>` contents | dropped, as the HTML standard did before 2025 | kept, as the standard and browsers now do (customizable select) | html5ever implements the current standard; `known.yml` lists the cases |
| `max_tree_depth` | counted on gumbo's stack of open elements | each element's depth where it is inserted, void elements excepted | html5ever doesn't expose its stack; the two agree on ordinary nesting and can differ after the adoption agency moves elements |
| the limit on cloned formatting elements | in `HTML5` only | the same limit, counted with the sizes of gumbo's structs, and also for the HTML4 names and `in_context` | they use the same parser, and the clones take memory there too |
| `Node#line` | of parsed nodes, HTML ones too; of a CDATA section or an entity reference, that of the node before it | in XML the line where the markup of the node ends, as libxml2 has it; 0 in HTML | html5ever reports lines per token, not per node |
| malformed XML | libxml2 reports the error, guesses at what was meant and goes on; `RECOVER` keeps the result | `STRICT` raises at the first fatal error, as do schemas. `RECOVER` goes on after those that real documents have, listed in docs/xml.md, and gives libxml2's tree; after any other the tree so far is kept. Always in `errors`. Namespace errors aren't fatal in either | half a feed is worse than libxml2's guess at it |
| recovery that loses less than libxml2's | `]]>` in text drops the text before it; an invalid character reference ends an attribute's tag; `&amp;` in text is lost after an undeclared entity; a character that isn't allowed ends a CDATA section, comment or processing instruction, and is U+FFFD in an attribute; a repeated attribute is there twice | the text stays; the reference is dropped; the character is dropped everywhere; the first attribute stays | nothing relies on losing it, and two attributes with one name can't be written as XML |
| XML error messages, lines and columns | libxml2's | lobzique's, with libxml2's `code`, `domain` and `level` where one fits; the position is where the problem was found | different parsers |
| entities in XML | an `EntityReference` node without `NOENT`, with the entity's text in it; `NOENT` drops one that isn't loaded | declared entities are always expanded; one that is external, or that an unread part of the DTD may declare, is an empty `EntityReference` node, with `NOENT` too, and a warning in `errors`. In attribute values it is dropped, as in libxml2 | a tree without the entity's text would only surprise; nothing external is ever loaded, so a node is all there is to write back |
| limits on XML | expansion to 5 times the input read so far past 1 MB, 10 MB for a text, comment or CDATA section, 40 levels of entities, 256 levels of elements; `HUGE` lifts them | the same, but no limit on the length of a text; attribute defaults count as expansion; `HUGE` allows 2048 levels and changes nothing else | |
| attribute defaults in the internal subset | applied with `DTDATTR`, `xmlns` ones always | always applied | XML 1.0, 3.3.2 |
| the internal subset | nodes for its declarations, comments and processing instructions, which XPath finds; `to_xml` writes them anew | its source on the DTD node, written back as it was | nothing in the inventory reads declarations |
| XML in other encodings than UTF-8 and UTF-16 | libxml2's and iconv's decoders | Ruby's transcoders, with the names the HTML4 decoder takes (HTML4 names, above); bytes invalid in the encoding end the parse | as for HTML4; XML 1.0, 4.3.3 |
| XML parse options | libxml2's | `RECOVER`, `NOBLANKS` and `HUGE` are read. `NOBLANKS` drops white space next to a tag, comment or processing instruction, unless it is all an element has, is next to CDATA, was written as a reference, or `xml:space="preserve"` applies | docs/xml.md |
| `XML::Reader` input | the first 4 KB are read when the reader is made; an error that the IO raises is a `SyntaxError`, "Unknown IO error" | read 4 KB at a time from the first `read` on; the IO's error is raised, and reading can go on | the IO's error says more |
| `XML::SAX` errors | with `recovery`, or `RECOVER` for a `PushParser`, the calls go on after a fatal error | a fatal error is always the last call before `end_document` | as for malformed XML, above |
| entities in `XML::SAX` | without `replace_entities`, those in attributes stay references; with it, external ones are loaded | always expanded in attributes, and dropped there if not declared; never loaded | as for entities in XML, above |
| other `XML::SAX` differences | calls for the comments and processing instructions of the DTD; a warning for a relative namespace URI; `characters` for each reference in a text | none; none; a text comes whole unless it is long | the internal subset, above; handlers have to join text anyway |
| `XML::Reader` errors | raised up to a chunk before the cursor gets to them, and by `attribute_hash` and `namespaces`, which parse the whole element | raised by the `read` that meets them, or by `outer_xml` of an element they are in | what comes before an error can be read |
| other `XML::Reader` differences | keeps CR LF in CDATA; `inner_xml` of a doctype has the comments in it; `base_uri` keeps dot segments of an absolute path; `state` is 3 once the input is read | LF; empty; removed; 3 at the end | XML 1.0, 2.11; RFC 3986 |
| `Node#canonicalize` | Ruby: `Document#canonicalize` with a block that looks for the node among the ancestors of each node | native, on the subtree | the same output, without calls into Ruby and in linear time |
| the block of `Document#canonicalize` | called while libxml2 writes, for some nodes more than once, and with the document and `nil` | called before anything is written, once for each node, attribute and namespace in scope but `xmlns=""`; a node it adds is not in the output | no Ruby call while the arena is borrowed |
| canonical forms of node sets | the attributes of an omitted element, and namespaces that the block left out, count as written; `xmlns=""` on omitted elements; 1.1 looks for `xml:lang` and `xml:space` only up to the nearest written ancestor | the specifications: only what is written counts; none; all ancestors, as in 1.0 | Canonical XML 1.0 and 1.1, 2.3 and 2.4; Exclusive XML Canonicalization, 3 |
| line feeds in canonical forms | next to any comment or processing instruction before the first written element | only next to those outside the document element | Canonical XML 1.0, 2.3; shows when one is canonicalized alone |
| `xml:base` in Canonical XML 1.1 | an empty one is always dropped; `a/` and `..` join to `.`, `/a` and `..` to `/..` | dropped only as the result of a join; joined to nothing and to `/` | Canonical XML 1.1, 2.4 |
| namespace URIs that `canonicalize` refuses | relative ones and any that isn't a valid URI, such as an IRI | relative ones; the message says which | the specifications refuse only those |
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
| `XML::Namespace` objects | one per libxml2 `xmlNs`, shared by the nodes that use it | one per prefix and URI in a document, so equal definitions in two places are the same object | the arena keeps namespaces as names, not objects; gems compare the namespace of a node with a definition |
| `xmlns=""` | a namespace with an empty URI, in `namespace` and its `href` | no namespace: `namespace` is `nil`. The definition is kept, and stops `namespace_inheritance`, but a copy to another document doesn't get one | Namespaces in XML 1.0, 6.2 |
| a namespace whose prefix has no matching definition in scope (`namespace=` where the prefix means something else, or a node moved away from its definition) | a definition further down can be dropped as if it were in scope, and an attribute copied to another document can lose its namespace | the definition and the namespace are kept | the output would have the nodes in another namespace, or in none |
| `Node#pointer_id` | the libxml2 node's address | the address of the document's data, which doesn't move, and the node id | arena nodes have no address of their own; the value is still unique among live nodes, which is what `==` needs |
| native parser module | `Gumbo` | `Html5ever` | named after the engine it binds |
| threads while parsing | `Timeout` and other threads wait for the parse | interrupts are handled, and threads may switch, between 64 KB chunks; the GVL is held | a long parse stalls neither the process nor `Timeout` (Memory model, rule 4) |

## How a call flows

- **Parsing.** `HTML5.parse(html)` → `HTML5::Document.parse` (Ruby: options,
  `HTML5.read_and_encode`) → `Html5ever.parse(string, url, self, …)` → the
  core builds an arena, a chunk at a time → it
  is wrapped as `self`, which may be Loofah's subclass → `initialize` →
  `@url`, `@quirks_mode`, `@errors`. `HTML4.parse(bytes)` →
  `HTML4::Document.parse` → `EncodingReader.detect_encoding` →
  `read_memory` → `EncodingReader.decode` → `Html5ever.parse` → the
  decoded `encoding` and libxml2's encoding errors.
  `XML(string)` → `XML::Document.parse` → native `read_memory` → the core
  detects the encoding, or `Document.transcode` decodes it in Ruby → the core
  builds an arena, a chunk at a time → `@url`, `@errors`.
- **Reading XML.** `XML::Reader(io)` → `Reader.new` → native `from_io` →
  `initialize`. `read` reads and decodes the IO as far as it needs
  → core `Reader::read` → `@errors`. The other methods answer from the cursor.
- **SAX.** `SAX::Parser#parse(io)` → `ParserContext.io` → native `native_io` →
  native `parse_with`, which takes one event at a time from the core
  `SaxParser`, calls the method of the `SAX::Document` for it, and reads the next
  4 KB when the core has no event left. `PushParser#<<` → `native_write` does
  the same with what it is given.
- **Mutation.** `node.add_child("<b>x</b>")` → `coerce` → `fragment`, which
  parses in the context of `node` (`HTML5::Node#fragment`) →
  `add_child_node_and_reparent_attrs` → native `add_child_node` → core
  `reparent` → the wrapper is repointed if the node was copied →
  `decorate!`.
- **Serialization.** `node.to_html` → `to_format` → `serialize` →
  `HTML5::Node#write_to` → native `html_standard_serialize` → a UTF-8
  string, encoded into the document's encoding with `&#x…;` for unmappable
  characters.
- **XML and XHTML**, and HTML in XML documents. `doc.to_xhtml` → `to_format` → `serialize` →
  `HTML5::Node#write_to` (`XML::Node#write_to` in XML documents) → native
  `native_write_to` → core `xml::write`, escaped and formatted as libxml2
  does → transcoded into the requested encoding, or the document's when
  libxml2 would switch to it → `io.write`.
- **Canonical XML.** `node.canonicalize(mode, prefixes)` → native
  `native_canonicalize` → core `canonicalize` on the subtree.
  `doc.canonicalize { |node, parent| … }` → native `canonicalize`, which
  calls the block for each node, then → core `canonicalize` on the node set.
- **XPath.** `node.xpath("//p[@id]")` → `Searchable#xpath` →
  `xpath_internal` → `XPathContext#evaluate(string)` → the core parses
  the string into the same trees CSS compiles to, then evaluates it.
- **Search.** `node.css("p.x", handler)` → `Searchable#css` →
  `xpath_query_from_css_rule` → `CSS::Selector.new` (the core parses and
  translates it for the class's `IMPLIED_XPATH_CONTEXTS`) →
  `xpath_internal` → `XPathContext#evaluate(selector, handler)` → the core
  evaluates, and handler calls run between rounds → ids → `wrap` →
  `NodeSet`.

## Keeping the architecture honest

- `test/test_class_tree.rb` walks every constant under `Lobzique` and checks
  it against Nokogiri:
  - classes and modules must have the same ancestors, so `is_a?`, `case`
    and `super` resolve the same;
  - constants must have the same values;
  - every class, module and constant in `inventory/contract.yml` must exist.
- Behavior tests are written once and run against both roots: the same
  module is included in a `…Nokogiri` and a `…Lobzique` test case, as in
  `test/xml/test_object_model.rb`. An assertion that fails only on Nokogiri
  is a wrong test, not a pass.
- The differential harness compares whole documents and what selectors
  find in them (plan.md decision 6).
