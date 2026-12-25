# Rust-backed HTML gem to take libxml2 out of Rails' default path

## Goal

Every Rails app ships libxml2 (C) via Nokogiri, and libxml2 is a steady source
of CVEs. Since 2025 its sole maintainer treats security reports as ordinary
public bugs and the README calls it foolish to use on untrusted data.
Sanitizing user HTML is exactly that use. Build a Rust-based gem covering only what Rails needs.

## Rails' dependency is HTML, not XML

- `rails-html-sanitizer` -> Loofah -> Nokogiri: `sanitize`, `strip_tags`,
  Action Text sanitizing. This is what forces Nokogiri into every lockfile
  (1.7.0, Feb 2026, still hard-depends on loofah ~> 2.25 and nokogiri).
- `rails-dom-testing`: `assert_select` / CSS matching (test-time, actionpack).
- Action Text: `ActionText::Fragment`, `html_conversion`, `markdown_conversion`
  find, replace and serialize nodes.
- actionpack `TestResponse#parsed_body` returns a Nokogiri doc for HTML.
- ActiveSupport `XmlMini` defaults to REXML (pure Ruby); Nokogiri is optional.
- Nokogiri's HTML5 parser (gumbo) still builds a libxml2 tree, so the HTML5
  path does not avoid libxml2.

## Scope

In: HTML5 parsing of documents and fragments (html5ever); arena DOM with
traversal and mutation; CSS selectors in Nokogiri's dialect, compiled to
XPath trees as Nokogiri compiles them to XPath strings; XPath 1.0 as
libxml2 evaluates it (decision 2); a serializer that
matches Nokogiri::HTML5 byte for byte; a sanitizer with Rails' Full / Link /
SafeList semantics.

Out (for now): XPath's namespace axis (decision 2), XSLT,
XSD 1.1, RelaxNG, DTD validation, HTML SAX, the HTML4 quirks parser (HTML4 names parse as HTML5,
see decision 3). XML came later (docs/xml.md).

This should be a drop-in replacement for Nokogiri. We will test by patching existing Rails app to use this gem, and that patching should be minimal.
Apps with no XML gems get the drop-in facade. All others plug lobzique into
Rails' seams (decision 1).

## Testing 

HTML (and XML) parsing has a lot of existing tests, specs, and data. We should use them instead of creating synthetic data for anything larger than a unit test for a method.

The Safety workflow already runs Miri, ASan (Rust and Ruby), GC.stress and
fuzzing (see README). To add once there is real code, roughly by value:

1. **Sanitizer properties.** Sanitizing untrusted HTML is the point of the
   gem, so these matter most:
   - re-parsing serialized output gives the same tree (mutation XSS, the
     classic sanitizer bypass);
   - sanitizing twice gives the same result as sanitizing once;
   - output matches Nokogiri::HTML5 (differential).

   Done. Scrubbing runs in Ruby (phase 3), so cargo-fuzz covers only the
   first, with the `html5_round_trip` target. `script/differential --mode
   sanitize` checks all three on the fixtures and the crawl. Rails::HTML5
   breaks the first two on some inputs as well, so lobzique has to break
   them on the same inputs. On the fixtures the two differ only in known
   `<select>` cases.
2. **DoS limits.** A Rust stack overflow on deeply nested HTML aborts the
   whole process instead of raising. Needs a depth limit (Nokogiri::HTML5
   has `max_tree_depth`), tests with very deep nesting, and fuzz
   `-timeout`/`-rss_limit_mb` so slow or memory-hungry inputs fail. Done
   for parsing and serialization: both limits, deep-nesting tests on a
   small stack, and `-timeout` in CI (libFuzzer's default `-rss_limit_mb`
   is 2 GB). CSS nests at most 32 parentheses deep. Selector evaluation
   costs what the XPath costs, as in Nokogiri: nested `:has(…)` grows with
   the document's size to the power of the depth, so the `css` fuzz target
   evaluates only shallow selectors on small documents. The contract's
   callers write their selectors in code; creek and mechanize interpolate
   values from the document into theirs.
3. **`cargo-deny`**: RustSec advisories, licenses, allowed sources.
   html5ever pulls in `tendril`, which is heavy on `unsafe` and has had
   advisories. Done: `deny.toml`, run by the cargo-deny workflow on every
   push and daily, since an advisory can appear without one.
4. **`#![forbid(unsafe_code)]` in `lobzique-core`**, keeping `unsafe` in the
   bindings. An index-based arena DOM doesn't need it; Miri then mostly
   checks dependencies. Done.
5. **GC compaction** (`GC.verify_compaction_references`,
   `GC.auto_compact`). GC.stress never moves objects; compaction breaks a
   stored Ruby reference that isn't pinned or updated. Started:
   `test/xml/test_object_model.rb` compacts with live wrappers; a CI run
   with `GC.auto_compact` is still to add.
6. **Leak check**: LSan with `RUBY_FREE_AT_EXIT=1`, or the `ruby_memcheck`
   gem. The ASan job has leak detection off because Ruby doesn't free
   everything at exit.
7. **Debug Ruby** (`ruby-version: debug`) for its internal assertions,
   which catch write-barrier mistakes once wrapped objects are marked
   write-barrier protected.

CI seeds the `html5` fuzz target from the WPT tree-construction and
html5lib tokenizer inputs.

## Phases

0. Prepare test fixtures.
1. Inventory the Nokogiri API used by Rails, Loofah, rails-dom-testing and the
   top ~50 gems; that list is the API contract. Done: `inventory/contract.yml`
   (152 entries in scope), method and findings in `inventory/README.md`.
   Tier 2 suites still have to run under the recorder.
2. Core crate + gem: parse, DOM, select, serialize. Differential-test against
   Nokogiri::HTML5 on real HTML (output must match: apps have stored Action
   Text content and snapshot tests; decision 6). The design is in
   `ARCHITECTURE.md`: Nokogiri's Ruby layer, ported, over native methods with
   Nokogiri's names, over the Rust engine. Steps:
   1. Skeleton. Done:
      - the class tree and constants;
      - the object model (wrappers, node cache, decorators, constructors);
      - the arena DOM.
   2. Parse and serialize together, so the differential harness starts
      enforcing: `Html5ever.parse`/`fragment`, `html_standard_serialize`,
      `HTML5.parse`. Done, with the read-only methods the harness's tree
      dump needs (`children`, `attribute_nodes`, `namespace`, `content`,
      `parent`). Fixtures and the crawl sample match except for the cases
      `test/differential/known.yml` explains.
   3. Read-only DOM: traversal, attributes and content, porting the rest of
      `node.rb` that needs no mutation. Done, and the differential harness
      compares each node's `path`, namespaces in scope and `lang`. Left
      out: `line` (html5ever reports lines per token, not per node; added
      later for XML, and 0 in HTML),
      `external_subset` (with `create_external_subset`), `description`
      (libxml2's HTML4 element table), and `matches?` and
      `ancestors(selector)`, which wait for CSS.
   4. Mutation: `reparent`, `coerce`, `inner_html=`, `replace`, `dup`.
      Done, with attribute and content editing, `root=`,
      `create_internal_subset` and NodeSet's mutators; the departures are
      in `ARCHITECTURE.md`. Left out: `Node#parse`/`in_context` (step 7),
      `XML::Document#fragment` (XML parsing),
      `matches?` (CSS), and `namespace=`, `default_namespace=` and
      `add_namespace_definition` (since added, `docs/xml.md` tier 2).
   5. CSS: selectors, Nokogiri's dialect, custom pseudo-class handlers.
      Done: `css`, `at_css`, `search`, `at`, `>`, `matches?`,
      `ancestors(selector)` and `NodeSet#filter`. Nokogiri's CSS means
      whatever the XPath it compiles to means (`a:first` is a position
      among siblings, `node.css("div p")` stays inside `node`), so instead
      of Servo's `selectors` the core ports Nokogiri's tokenizer, parser
      tables and visitor and evaluates the XPath tree it builds as libxml2
      would. The differential harness compares what 38 contract selectors
      find in every case, WPT's selectors on their test document, and the
      selectors of Nokogiri's visitor tests on its test page.
   6. XPath (decision 2). Done: `XPathContext#evaluate` parses XPath
      strings for `xpath`, `at_xpath` and `search` on nodes, node sets,
      documents and fragments, and returns what libxml2 would: node sets,
      strings, numbers and booleans, with variables and custom functions.
      The parser reads XPath 1.0 as libxml2 does and raises libxml2's error
      codes; evaluation raises libxml2's codes for unknown variables and
      functions, wrong types and wrong numbers of arguments. The
      differential harness compares what libxml2's own XPath regression
      expressions, the XPath of Nokogiri's visitor tests, and a set of
      function calls on every case return. libxml2 quirks kept:
      `node()` passes neither doctypes nor fragments, `.` is no step at
      all, `descendant-or-self::node()/x` becomes `descendant::x` only when
      `x` has no predicates, and numbers are read and printed as libxml2
      does it, not correctly rounded. One quirk is not kept: from a
      fragment `.//p[@id]` finds the fragment's children, as `.//p` does
      (ARCHITECTURE.md, Departures).
   7. `Node#parse` and `in_context`: the HTML5 fragment parser with the
      node as context. Done, in HTML documents; XML documents raise
      `NotImplementedError` (decision 4). The departures are in
      `ARCHITECTURE.md`. Parsing with the HTML4 names (decision 3) waits
      for the facade, because seam mode never reaches it.
   8. XHTML output (`native_write_to`) for premailer. Done: `to_xhtml`,
      `to_xml`, `write_to` and the `write_*_to` methods on nodes, node
      sets, documents and fragments, through libxml2's XML and XHTML
      serializer ported to the core. The differential harness compares
      five outputs per case (XML, XHTML, XHTML in US-ASCII, the first
      element's XHTML, XHTML with no encoding). libxml2's HTML serializer,
      which `to_html` reaches only in XML documents, came with XML
      (`docs/xml.md`).

   Later, once profiling shows where it pays: move hot ported Ruby methods
   into Rust. Methods that subclasses and mixins override (`to_s`,
   `serialize`, `fragment`, `initialize`, `coerce`) stay Ruby entry points.
3. Sanitizer vendor. Built: `Lobzique::Sanitizer`, set as
   `config.action_view.sanitizer_vendor` and
   `config.action_text.sanitizer_vendor` (README). It parses, scrubs and
   serializes with lobzique and matches `Rails::HTML5::Sanitizer` byte for
   byte.
   - **Scrubbing stays in Ruby.** App scrubbers (`sanitize(html,
     scrubber:)`, `ActionText::ContentHelper.scrubber`) are public API and
     have to run on lobzique nodes anyway. Running Loofah's and Rails'
     scrubbers and `Loofah::HTML5::Scrub` on both sides keeps the safe
     lists and the URI and CSS rules identical without a copy to maintain.
     Only what names Nokogiri's classes is ported (`ARCHITECTURE.md`). The
     sanitizers are rails-html-sanitizer's concerns with the parser
     swapped, so `require "lobzique/sanitizer"` accepts only
     rails-html-sanitizer 1.7.1–1.7.x. Neither gem is a runtime dependency.
   - **Tests.** rails-html-sanitizer's sanitizer, scrubber and Rails API
     suites, actionview's vendor tests and Loofah's scrubbing suites run
     from `test/fixtures` on both Loofah and lobzique. Every sanitizer
     result is checked against what `Rails::HTML5` gives.
     `script/differential --mode sanitize` compares six configurations on
     the fixtures (every push) and on the crawl (weekly).
   - **Departure.** html5ever keeps markup inside `<select>` (customizable
     select), so output differs when `select` is allowed. The text of
     raw-text elements inside a `select` is escaped, so browsers on either
     set of rules parse it the same way (README, `known.yml`).

   - **Apps' suites.** Campfire, Fizzy and Loomio pass with the same
     results on Nokogiri and on lobzique; Lobsters runs on the facade
     (phase 5). Per-app results and the method are in `docs/app-suites.md`.

   Later:
   - a Rust scrubber for calls without an app scrubber (`PermitScrubber`
     with the default or given lists, `TextOnlyScrubber`,
     `TargetScrubber`), if profiling shows Ruby scrubbing matters. It would
     be checked against the Ruby path in the differential harness;
   - for the facade: Loofah's `text`/`to_text`, `Document.parse`'s removal
     of comments before `<html>`, and the HTML4 sanitizer names.
4. Action Text + assert_select: actiontext and actionview suites green, with
   rails-dom-testing's `default_html_version` set to `:html5` (decision 3).
   - **Action Text.** Built: `require "lobzique/action_text"` sets Action
     Text's memoized document classes and patches `Fragment.wrap`
     (decision 1, README). `test/action_text` runs the cases of Action
     Text's `content_test.rb` that need no database on Nokogiri and on
     lobzique. `script/differential --mode action_text` reads the sanitize
     corpus and the markup in Action Text's tests as `ActionText::Content`
     and compares stored HTML, Trix HTML, plain text, attachments and
     links: on the fixtures (every push) and the crawl (weekly) they differ
     only in the known `<select>` cases and, on one crawled page, the
     CR-after-`&` case.
   - **assert_dom.** Built: `require "lobzique/rails_dom_testing"` gives
     lobzique's HTML5 classes wherever rails-dom-testing picks Nokogiri's,
     and ports the two methods that build Nokogiri node sets (decision 1,
     README). `test/rails_dom_testing` runs rails-dom-testing's suites from
     `test/fixtures` as they are (`:html4`, so on Nokogiri) and with
     `:html5` on Nokogiri::HTML5 and on lobzique. With `:html5`, two tests
     fail on both roots: they expect libxml2's tree, which keeps the
     newline after `<pre>` and `<textarea>`. On lobzique, the invalid-selector
     tests get `Lobzique::CSS::SyntaxError`. Three tests that substitute a
     Regexp into `:match` fail on every root, `:html4` included: Nokogiri
     1.19.5 reads CSS escapes in strings, and rails-dom-testing 2.3.0 passes
     the Regexp's source unescaped, so `\d` becomes U+000D
     (rails/rails-dom-testing#136).
   - **Rails' suites.** `mise run measure:rails` (`script/rails`) runs
     actiontext's, actionview's and actionpack's suites at the Rails tag of
     our Gemfile.lock, with our loofah, rails-html-sanitizer and
     rails-dom-testing: as checked out (baseline), and on lobzique (the
     sanitizer vendor, both seams, `:html5`). actionview and actionpack boot
     no app, so they default to `:html4` and `Rails::HTML4::Sanitizer`;
     they also run on Nokogiri with what `load_defaults` 7.1 sets (html5),
     and lobzique is compared with that. On v8.1.4.1:

     | suite | runs | baseline | html5 | lobzique |
     |---|---|---|---|---|
     | actiontext | 118 | 1 error | – | 1 error |
     | actionview | 3205 | 0 | 0 | 1 failure |
     | actionpack | 4138 | 0 | 1 failure | 5 failures |

     - actiontext: `JavascriptPackageTest` needs yarn, in both modes.
     - html5: `CollectionCacheTest` expects libxml2's tree, which wraps
       text in `<p>` and has no `<head>`.
     - lobzique: the other five assert Nokogiri's classes for
       `rendered.html`, `html_document` and `parsed_body`, which the README
       lists as a seam-mode limit.
5. The `nokogiri` facade (decision 1): lobzique under Nokogiri's name for
   apps with no XML gems, with one Gemfile line,
   `gem "nokogiri", git: "https://github.com/razumau/lobzique"` (or
   `path:`). Bundler finds both gemspecs there. Steps:
   1. The gem. Done: `facade/nokogiri.gemspec` and `facade/lib/nokogiri.rb`
      name the module, load lobzique, and port `version/info.rb`
      (decision 1). Requiring lobzique before the facade raises, since the
      two modules would differ. `rake test:facade` runs `test/facade` in its
      own bundle (`test/facade/Gemfile`, the main lockfile's versions), as
      real Nokogiri can't load beside the facade. There, Loofah has its
      HTML5 classes and `Rails::HTML5::Sanitizer` runs unpatched.
      rails-html-sanitizer's suites pass on the HTML5 side except the two
      `<select>` cases below; Loofah's HTML5 side passes but for
      `Nokogiri.HTML`; everything HTML4 (`Rails::HTML4`, Loofah's HTML4
      classes, rails-dom-testing's default `:html4`) waits for step 2.
   2. HTML4 parsing (decision 3). Done: `HTML4::Document.parse`,
      `read_memory`, `read_io`, `title`, `meta_encoding`,
      `DocumentFragment.parse` and `#initialize`, `HTML4.parse`/`fragment`,
      `Nokogiri.HTML`/`HTML4` and `XML::Document#url`, with the HTML5
      parser in `body` for fragments and no context for
      `Document#fragment`, as `script/html4/shim.rb` measured. The input is
      decoded as libxml2 2.13.9's source does it (ARCHITECTURE.md, HTML4
      names): EncodingReader's last `<meta>`, canonical names for libxml2's
      built-in decoders, the in-parse `<meta>`, the raw `HTTP-EQUIV` search
      within what an IO has buffered, ISO-8859-1 otherwise, and libxml2's
      encoding errors. `test/html4/test_parsing.rb` runs 26 encoding cases
      on both roots. `script/differential --mode html4` compares
      `document.encoding` and the decoded text, from a String and an IO:
      on the fixtures every case matches but 37 tokenizer inputs whose
      markup the parsers read differently; on the crawl 3069 of 3107
      pages match, and the rest are bytes invalid in the declared encoding
      (18), libiconv's and Ruby's tables (18), and two single pages
      (`known.yml`).
      Open: invalid bytes, `docs/html4-invalid-bytes.md`; U+FFFD until
      then.
   3. Facade suites. In `test:facade`: Loofah's, rails-html-sanitizer's
      and rails-dom-testing's suites from `test/fixtures` as they are,
      2055 runs, all passing but what's left out with a reason: XML
      (decision 4), and tests of libxml2's tree (the HTML 4.0 doctype,
      lowercased SVG names, the newline after `<pre>`, rails-dom-testing's
      tests of which parser runs) and rails/rails-dom-testing#136, which
      fails on Nokogiri too.
   4. Apps and README. Done: `measure:apps` has a facade mode
      (`docs/app-suites.md`). Lobsters and Fizzy give the same results as
      on Nokogiri. Campfire has two new errors, from `assert_select` on an
      SVG response, which Action Dispatch parses as XML (decision 4);
      that is the first XML to weigh for the facade. DocuSeal doesn't run
      outside its Linux image. `facade/README.md` says who the facade is
      for and what differs.
   `<select>`: decided, the facade patches Loofah. Its `scrub!` ends with
   the vendor's `EscapeRawTextInSelect` (ARCHITECTURE.md, the nokogiri
   facade), and rails-html-sanitizer's `<select>` tests pass on it.

## Decisions from the inventory

Evidence is in `inventory/README.md` and `inventory/summary.md`. Call sites
are in `inventory/raw/src`.

1. **Gem name and namespace.** Decided: core under `Lobzique`, plus a
   `nokogiri` facade gem.

   actionpack, actiontext, loofah, rails-html-sanitizer and rails-dom-testing
   all hard-depend on `nokogiri`. In 15 of 19 public apps, another runtime gem
   needs it as well (ruby-saml 7, sanitize 6, inline_svg 5, reverse_markdown
   5, fog-xml 4). Bundler allows one gem per name and Ruby one `Nokogiri`
   constant, so a gem that *is* `nokogiri` can only go into apps with no XML
   gem left.
   - **Core.** `Lobzique::` mirrors Nokogiri's class tree (XML::Node,
     NodeSet, HTML5::Document, …), so the facade stays thin.
   - **Seam mode** (any app). Real nokogiri stays installed, but Rails' HTML
     never reaches libxml2:
     - sanitizer: through `sanitizer_vendor` (phase 3);
     - Action Text: `ActionText.html_document_class` and
       `html_document_fragment_class` are memoized ivars, so they can be
       overridden. `Fragment.wrap` checks
       `when Nokogiri::XML::DocumentFragment` and needs a patch, or it parses
       the HTML a second time;
     - rails-dom-testing: the parser classes are hard-coded in
       `html_document`/`html_document_fragment`, and `nodeset` checks
       `is_a?(Nokogiri::XML::NodeSet)`. Both need patches.
   - **Facade mode** (Lobsters, Fizzy, Campfire, DocuSeal). One Gemfile line,
     `gem "nokogiri", git:/path:`, with a version that satisfies `~> 1.x`.
     Rails and Loofah run unpatched and libxml2 is gone.

   Phases 2–4 built the core for seam mode only; phase 5 builds the facade,
   a separate gem in `facade/`. Nothing in the core gem defines `Nokogiri`
   or behaves differently because a facade might load it:

   - **Class names.** Decided: the facade defines `module Nokogiri` and
     `Lobzique = Nokogiri` before requiring lobzique, so the same class
     objects report `Nokogiri::…` in facade mode and `Lobzique::…` in seam
     mode (`inspect`, error messages, exception names in error trackers).
     What the core has to do: name the root only through the `Lobzique`
     constant (`module Lobzique`, `define_module("Lobzique")` in the
     extension, which returns an existing module), and build messages from
     `self.class`/`rb_obj_classname`, never from a literal `"Lobzique::"`
     or `"Nokogiri::"`. Neither gemspec may define either module, since
     Bundler evaluates every gemspec in the repository at setup.
   - **Version and `uses_gumbo?`.** Decided: the facade is version 1.19.7,
     the Nokogiri whose Ruby layer lobzique ports, and `Nokogiri::VERSION`
     says so; `Lobzique::VERSION` is defined only when absent. That
     satisfies Loofah 2.25's `>= 1.19.5` and the rest of Rails' gems. The
     only runtime reader in the inventory is `Loofah.html5_support?`, which
     needs `Nokogiri.uses_gumbo?`; without it Loofah skips its HTML5 classes
     and rails-html-sanitizer doesn't define `Rails::HTML5::Sanitizer`. The
     facade answers it, `uses_libxml?` and `VERSION_INFO` with Nokogiri's
     own `version/info.rb`, over constants that claim libxml2 2.13.9, the
     version whose behavior the core reproduces.
   - **`libxml2?`.** Loofah's `force_correct_attribute_escaping!`
     percent-escapes spaces and quotes in `href`, `action`, `src` and `a`'s
     `name` when `Nokogiri::VersionInfo.instance.libxml2?` is true. In seam
     mode it is true, and the vendor matches `Rails::HTML5` because of
     that, so the facade has to answer true as well.
   - **HTML4 parsing.** Decided in decision 3, built with the facade
     (phase 5).
2. **XPath.** Decided: XPath 1.0 as libxml2 evaluates it, without the
   namespace axis.

   Runtime HTML code uses a fixed set of expressions:
   - Loofah: `/html/body`, `./body`, `./form`, `//p[br[following-sibling::br]]`
   - html-pipeline: `.//text()`
   - inline_svg: `//comment()` (XML document, waits for decision 4)
   - roadie: `html`, `html/head`, `html/head/meta`
   - reverse_markdown: `li`, `preceding::text()[1]`

   A location-path subset covered those, but the engine CSS needs already
   had functions, operators and unions, so a subset only refused what it
   could evaluate. mechanize, for one, needs more
   (`string(((/html/head | /html | /head | /)/title)[1])`).

   - Values: node sets, strings, numbers and booleans, as Nokogiri returns
     them. Variables are strings, as `register_variable` binds them.
   - Functions: XPath 1.0's, Nokogiri's `nokogiri-builtin:css-class` and
     `local-name-is`, and libxml2's `escape-uri`; any other name is the
     handler's, as in Nokogiri.
   - The namespace axis raises `XPath::UnsupportedError`, a subclass of
     `Nokogiri::XML::XPath::SyntaxError`: Nokogiri returns
     `XML::Namespace` objects in node sets, and nothing in the inventory
     asks for them.
   - Predicates, parentheses and argument lists nest at most 32 deep, as
     CSS does. Operators of one precedence make a list, so long chains of
     them cost no stack.

   `Rails::HTML::Sanitizer#remove_xpaths` is private and called only from
   its own tests. It is a hook for subclasses.

   Capybara: rack_test needs XPath 1.0 through the `xpath` gem and
   `Nokogiri::CSS.xpath_for`. It is test-only in all 16 apps that have it.
   - Seam mode: Capybara keeps using real Nokogiri.
   - Facade mode: rack_test works. Lobsters' feature specs pass on the
     facade (`docs/app-suites.md`): Capybara sends CSS to `Node#css` and
     its own XPath to `Node#xpath`. The `xpath` gem's `css` expression
     calls `CSS.xpath_for`, which returns the strings Nokogiri's visitor
     writes: the core has that visitor twice, building trees for `css`
     and writing strings for `xpath_for`, and the `css` fuzz target holds
     the two to the same meaning. `CSS::Parser#parse`, `CSS::Node` and
     visitors with their own `visit_*` methods stay out.
3. **HTML4 entry points.** Decided: the HTML4 names use the HTML5 parser
   and serializer but libxml2's encoding handling. This is for facade mode
   only, and is built with the facade.

   The constants have to exist either way:
   - Loofah always subclasses `HTML4::Document`;
   - rails-dom-testing always builds `{ html4: Nokogiri::HTML4::Document }`;
   - `nodeset` calls `Nokogiri::HTML::Document.new`.

   `HTML`, `HTML4`, `HTML4::Document` and `HTML4::DocumentFragment` keep
   Nokogiri's names and hierarchy (`HTML5::Document < HTML4::Document`), so
   `is_a?` and subclassing work. Only their parser and serializer change.
   Who this affects:
   - premailer, roadie, reverse_markdown, html2text, inky-rb, mechanize and
     html-pipeline always use HTML4;
   - Rails' own suites use HTML4;
   - rails-dom-testing uses HTML4 when `load_defaults` < 7.1;
   - Capybara uses HTML4 unless `use_html5_parsing` is set.

   Seam mode never parses with them, so phase 2 doesn't build it:
   - Loofah's HTML4 classes subclass real Nokogiri;
   - Action Text picks `HTML5::Document` whenever `HTML5` is defined, and
     the seam sets its classes anyway;
   - the rails-dom-testing patch sends `:html4` to real Nokogiri. Rails'
     own suites default to `:html4`, so phase 4 runs them with `:html5`,
     and tests written against libxml2 output need triage.

   Measured with Nokogiri 1.19.4 by `mise run measure:html4`
   (`script/html4`): the suites of the gems above (Capybara left out) and of
   Loofah and rails-html-sanitizer, with real Nokogiri's HTML4 names sent
   through gumbo. Tests that pass on libxml2 and fail this way are below.
   Not counted: 20 failures in `html5-tree` mode where libxml2's serializer
   writes gumbo's SVG and MathML namespaces as `svg:`/`math:` prefixes, or
   writes `</wbr>`, which an HTML4-style serializer for HTML5 trees
   wouldn't do.

   | cause | tests | what |
   |---|---|---|
   | tree building | 31 | table parts outside a table (inky-rb 11, premailer 3), frameset content (mechanize 5), rails-dom-testing's tests of which parser runs (5), the leading newline in `pre`/`textarea` (3), stray `</p>` (2), attributes without a value, empty documents |
   | encoding | 19 | `document.encoding` is UTF-8 instead of the declared charset (mechanize 13, premailer, roadie); libxml2's encoding aliases (`UTF8`, `ISO_8859-1`); invalid bytes, which libxml2 reads as Latin-1 |
   | serializer | 11 | decimal character references and no `&nbsp;`, `<` escaped in attributes, URI attributes percent-escaped, the `Content-Type` meta, the HTML 4.0 doctype, formatting newlines |

   So:
   - **Parser: HTML5.** The tree failures are the cost. inky-rb breaks: it
     builds its components from `<th>`/`<tr>` strings inserted into custom
     elements, which HTML5 ignores in any fragment context, `template`
     included. The facade README lists these differences.
   - **Serializer: HTML5.** An HTML4-style serializer fixes at most the
     serializer row, in 4 gems, and none of the tree failures. If app
     snapshot tests need it, the doctype and decimal references are the
     cheapest to add.
   - **Encoding: libxml2's.** Port `html4/encoding_reader`, keep the given
     or detected encoding as `document.encoding`, accept libxml2's aliases,
     and decode invalid bytes as libxml2 does. The HTML5 serializer already
     encodes into `document.encoding`.

   `sanitizer_vendor` defaults to `Rails::HTML4::Sanitizer` before
   `load_defaults 7.1`, so on the facade those apps sanitize with the HTML5
   parser. rails-html-sanitizer's suite passes that way. The facade README
   still recommends 7.1+ defaults or setting `Rails::HTML5::Sanitizer`.
4. **XML parsing for SVG.** Superseded by `docs/xml.md`. inline_svg calls `XML::Document.parse` on SVG
   files at runtime (5 of 19 apps).

   Decided: HTML first. XML users wait, smallest first: inline_svg (parse,
   attribute edits, `//comment()`), then fog-xml and twilio-ruby. ruby-saml
   needs XSD, C14N and namespaced XPath, which came last (docs/xml.md). sanitize
   (HTML5 only), reverse_markdown, premailer, roadie and html-pipeline are
   HTML gems and belong to the HTML work; the last four parse with the HTML4
   names (decision 3).

5. **Object model and bindings.** Decided: copy Nokogiri's identity and
   lifetime rules, because Loofah and app code depend on them. What Nokogiri
   does (`ext/nokogiri/xml_node.c`, `xml_document.c`):
   - wrapping the same node twice returns the same Ruby object: the
     document keeps every wrapper in `@node_cache`, so `equal?`, instance
     variables and modules added with `extend` survive;
   - `Document#decorate` runs on each new wrapper and again after
     reparenting, extending it with the modules in `decorators`;
   - a wrapper marks its document; unlinked nodes live until the document
     is collected;
   - attributes are nodes too (`Attr`, with `parent` and `document`);
   - moving a node to another document copies it and points the existing
     wrapper at the copy; wrappers of its descendants stay on the old copy;
   - inserting a text node copies it, and inserting next to a text node
     merges the two the way libxml2 does, so `children.size` changes.

   lobzique:
   - **Arena per document.** `lobzique-core` holds one arena per document
     with `u32` node ids. Nodes, attributes included, are never freed before
     their document, which matches Nokogiri's unlinked-node lifetime.
     Fragments and their nodes live in their document's arena. No `unsafe`.
   - **Wrappers.** A node wrapper holds its document and its id, both
     replaceable for cross-document moves. The document wrapper owns the
     arena and a node cache (id → wrapper). Both mark with
     `mark_movable` and implement `compact`, so the compaction tests
     (Testing, item 5) pass.
   - **Classes.** The wrapper class follows the node type
     (`Element`, `Text`, `Comment`, `CDATA`, `DTD`, `Attr`,
     `DocumentFragment`). Documents and fragments are created through
     `allocate` and Ruby `initialize`, so Loofah's subclasses and
     overridden `initialize` work.
   - **Borrowing.** The arena sits in a `RefCell`, and no borrow is held
     across a call into Ruby (decorators, blocks in `traverse`/`each`,
     custom CSS pseudo-class handlers). A re-entrant mutation then can't
     panic.
   - **Memory model.** Kept as simple as it can be explained: Ruby's GC
     owns everything, data crosses by copy, a borrow lasts one closure
     with no Ruby inside, and the GVL is always held (ARCHITECTURE.md, "Memory
     model"). Releasing the GVL for large parses was built and removed:
     it was the extension's only memory-unsafe code, and no caller in the
     inventory needs it. Borrowed strings and a GVL release come back
     only with a benchmark that needs them.
   - **Depth.** Tree building, traversal, serialization and drop are
     iterative, so input depth can't overflow the Rust stack. The parser
     enforces Nokogiri::HTML5's `max_tree_depth` (400) and `max_attributes`
     (400), with the same errors.
6. **Differential testing.** Decided: Nokogiri is a development dependency,
   and the harness runs both implementations in one process on the same
   input (the namespaces don't collide in seam mode). The pinned
   `Gemfile.lock` version is the oracle; bumping it is a reviewed change.
   - **Compared.** `to_html` bytes, plus a tree dump (node type, name,
     namespace, attributes, text) that locates a difference, and the paths
     of what selectors find and what XPath returns from the top node and
     its first element.
   - **Corpus.**
     - Every push: inputs from `test/fixtures` (WPT tree-construction and
       sanitizer `.dat`, html5lib tokenizer inputs, DOMPurify payloads,
       Loofah, Nokogiri and Action Text assets, the selectors of WPT and of
       Nokogiri's visitor tests, the XPath those tests expect, and libxml2's
       XPath regression expressions).
     - A weekly job: a pinned Common Crawl sample, a byte range of one WARC
       file per entry, checked by SHA-256. It is downloaded, never
       committed. A divergence found there is minimized into a small case
       written for the repo, not copied from the page.
   - **Known divergences.** Listed with a reason in
     `test/differential/known.yml`. Anything else fails.
   - **Before the parser exists.** The harness reports itself skipped while
     `Lobzique::HTML5.parse` is undefined, so CI starts enforcing it as soon
     as parsing lands.

Three extra phase 2 requirements came out of the inventory:

- **XPath** (decision 2), with `xpath`/`at_xpath` on Node, NodeSet and
  Document.

- **Extension points.** Loofah's `Document#decorators` hook, subclassing of
  the Document/Fragment classes, and Nokogiri's class names and constants
  for `case`/`is_a?` checks.
- **CSS dialect.** A front end for Nokogiri's selector extensions:
  `[@attr]`, `:first`, custom pseudo-class handlers passed to `css`, and
  `CSS::SyntaxError`.
