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
differ, the difference is listed in [departures.md](departures.md), with the reason.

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

**Facade-safe.**
- Code inside `module Lobzique` refers to constants relatively or through
  `Lobzique`.
- Messages are built from classes (`"must be a #{XML::Node}"`), never from a
  literal root name.
- So a facade that sets `Lobzique = Nokogiri` gets `Nokogiri::…` in every
  message.

### HTML4 names

The HTML4 names parse with the HTML5 parser but decode their input as
libxml2 2.13 does, so `document.encoding` and the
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

**Why the HTML5 parser.** lobzique has one parser for HTML. The cost of that was measured with `mise run measure:html4` on Nokogiri 1.19.4: the
suites of ten gems ran with Nokogiri's HTML4 names sent through its HTML5 parser.
These tests pass on libxml2 and fail this way:

| cause | tests | what |
|---|---:|---|
| tree | 31 | table parts outside a table (inky-rb, premailer), `<frameset>` content (mechanize), the newline after `<pre>` and `<textarea>`, stray `</p>` |
| encoding | 19 | `document.encoding`, the encoding names of libxml2, invalid bytes |
| serializer | 11 | character references, URI escaping, the HTML 4.0 doctype, formatting newlines |

The encoding rules of libxml2 are ported because of this result. The tree failures remain, and
inky-rb does not work. An HTML 4 serializer would fix only the last row
([#23](https://github.com/razumau/lobzique/issues/23)).

### Seams and facade

actionpack, actiontext, loofah, rails-html-sanitizer and rails-dom-testing all
depend on the `nokogiri` gem. In 15 of the 19 public apps in the inventory, another
runtime gem does too. Bundler allows one gem for each name, so there are two modes:

- **Seams.** The real nokogiri gem stays installed. Rails sends its HTML to
  lobzique through the three seams below.
- **Facade.** The `lobzique-nokogiri` gem replaces the real one, through Bundler's
  `override`. This needs Bundler 4.1.

The core gem never defines `Nokogiri`, and does not change its behavior because a
facade may load it. No gemspec may define `Nokogiri` or `Lobzique`, because Bundler
evaluates each gemspec in the repository at setup.

`lobzique-nokogiri` has the version of lobzique. `Nokogiri::VERSION` is 1.20.0, the Nokogiri whose
Ruby layer lobzique ports. Loofah reads two answers at runtime: without
`uses_gumbo?` it skips its HTML5 classes, and with `libxml2?` it percent-escapes some
attributes. Both are true on the facade, so sanitized output is the same in both
modes.

### Sanitizer vendor

`require "lobzique/sanitizer"`, not loaded by `require "lobzique"`. It ports from Loofah only what names Nokogiri's classes:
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

### Action Text seam

`require "lobzique/action_text"`, not loaded by `require "lobzique"`. It sets the instance variables that memoize
`ActionText.html_document_class` and `html_document_fragment_class` to
lobzique's HTML5 classes, and prepends a `Fragment.wrap` that takes a
lobzique fragment as it is; Action Text's own checks for
`Nokogiri::XML::DocumentFragment` and would parse the fragment's HTML
again. The rest of Action Text runs unchanged on lobzique nodes.

### rails-dom-testing seam

`require "lobzique/rails_dom_testing"`, not loaded by `require "lobzique"`. Three prepended methods:
- `Rails::Dom::Testing.html_document` and `html_document_fragment` give
  lobzique's HTML5 classes where rails-dom-testing's own choice is
  Nokogiri's, so its version checks and errors are its own and `:html4`
  stays on Nokogiri;
- `SelectorAssertions#nodeset` wraps a lobzique node in lobzique's
  `NodeSet`;
- `HTMLSelector#filter`, ported from rails-dom-testing 2.3.0, builds
  lobzique's `NodeSet` for lobzique matches. It is private and changed in
  2.3.0, so the seam accepts only 2.3.x.

Nokogiri objects take rails-dom-testing's code in all three.

### The nokogiri facade

A separate gem, `lobzique-nokogiri`, in `facade/`. It is pure Ruby, released with
lobzique, and requires the same version of it. Its name differs from Nokogiri's
because RubyGems.org has one gem for each name. `facade/lib/nokogiri.rb` defines `module Nokogiri`, sets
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

`facade/lib/nokogiri/kernel_gem.rb` prepends to `Kernel#gem`, so that
`gem "nokogiri", "> 1.10.8"` is checked against `Nokogiri::VERSION`. Bundler's
own `Kernel#gem` knows only the names in the bundle and raises. Bundler gives a
gem no way to run code before it is required, so a call before the facade loads
still raises.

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
     ([departures.md](departures.md)). If a handler edits the document, the next round sees the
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
| `html5::selectedcontent` | copies the selected option into `<selectedcontent>` after the parse, which html5ever leaves to the sink |
| `html5::serialize` | `html_standard_serialize`, byte for byte with Nokogiri::HTML5 |
| `xml::input`, `xml::tokenizer`, `xml::lookup`, `xml::dtd` | the XML parser (`docs/xml.md`): encoding detection and decoding, a pull parser that checks well-formedness and namespaces and expands entities, the search for the end of markup in input that comes in pieces, the internal subset |
| `xml::parse` | the tokenizer's events into the arena, a chunk at a time: documents (`DocumentParser`) and content in the scope of a node (`FragmentParser`, in a scratch document) |
| `xml::events` | the tokenizer's events for `xml::parse` and `xml::reader`, without the white space `NOBLANKS` drops |
| `xml::reader` | `XML::Reader`'s cursor: the open elements and the current event. `outer_xml` and `inner_xml` queue the events of the current element, which the cursor reads later |
| `xml::sax` | `XML::SAX`'s events: the tokenizer's, with the names of end tags, and errors among them |
| `xml::serialize` | `native_write_to`: libxml2's `xmlSaveTree` for XML and XHTML output, with its escaping, formatting, XHTML 1.0 appendix C rules and encoding switch; the binding transcodes the result |
| `xml::html` | `native_write_to` for `to_html` in XML documents: libxml2's `htmlNodeDumpFormatOutput`, with its formatting, URI escaping, `Content-Type` `<meta>` and named entities where no encoding is known |
| `xml::c14n` | `canonicalize`: Canonical XML 1.0 and 1.1 and Exclusive XML Canonicalization 1.0, of a document, a subtree or a node set |
| `xml::schema` | `XML::Schema`, XSD 1.0 on the arena: `source` (the schema's documents, with the local files it includes and imports), `syntax` (the schema for schemas as a table), `compile` (documents to `components`, which refer to each other by index), `content` (content models as automata with counters), `value`, `simple` and `pattern` (built-in types, facets, regular expressions matched in linear time over `unicode`, which `script/generate_unicode_tables` generates), `identity` (`unique`, `key`, `keyref`) and `validate` (the walk over a document, without recursion). `docs/xml.md`, "XSD validation", has the reasons |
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
  which stands for none. An element that one of these put in the XHTML namespace has
  a prefix or the empty one too, and shows its namespace. Other HTML elements
  have no prefix and show no namespace.

## XPath

XPath 1.0, as libxml2 evaluates it, without the namespace axis. A smaller subset
would cover the fixed expressions that HTML gems use. But the engine that CSS needs
already has functions, operators and unions, so a subset would only refuse what the
engine can evaluate.

- Variables are strings, as `register_variable` binds them.
- The functions are those of XPath 1.0, Nokogiri's `nokogiri-builtin:css-class` and
  `local-name-is`, and libxml2's `escape-uri`. Any other name belongs to the handler.
- These quirks of libxml2 are kept: `node()` matches neither doctypes nor fragments,
  `descendant-or-self::node()/x` becomes `descendant::x` only when `x` has no
  predicates, and numbers are read and printed as libxml2 does it, not correctly
  rounded.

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
  find in them (`docs/testing.md`).
