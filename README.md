# lobzique

lobzique is an HTML and XML library for Ruby. It has the API of [Nokogiri](https://nokogiri.org), but it does not use libxml2. The Ruby code is a  port of Nokogiri's Ruby code. The native code is written in Rust.

Rails uses Nokogiri to sanitize HTML that users write. Nokogiri keeps its documents in libxml2, a C library, so this HTML goes through C code. lobzique exists to take libxml2 out of that path.

lobzique does not implement all of Nokogiri. It covers the parts that Rails, Loofah, rails-html-sanitizer, rails-dom-testing and about 50 other popular gems use.

## Status

lobzique is new. Consider this before you use it:

- The first commit is from October 2026.
- We only run a few small apps with lobzique in place of Nokogiri.
- We have not published benchmarks ([#18](https://github.com/razumau/lobzique/issues/18)). Do not expect lobzique to be faster than Nokogiri.
- Most of the comparison tests use the same reference: Nokogiri. See [How we test it](#how-we-test-it) for what the tests do not show.

## Two ways to use it

| | Seams | Facade |
|---|---|---|
| What you do | Add the `lobzique` gem and some configuration | Replace the `nokogiri` gem with `lobzique-nokogiri` |
| Real Nokogiri | Stays installed | Leaves the bundle |
| What uses lobzique | The Rails features that you select | All code that calls `Nokogiri` |
| What still uses libxml2 | All other code | Nothing |
| Risk | Limited to the selected features | Any gem that needs a missing part of Nokogiri fails |
| Installation | RubyGems | RubyGems, needs Bundler 4.1 |

Start with the seams. You can enable them one at a time, and you can remove them again without other changes. Use the facade if you want to remove libxml2 fully, and if your gems do not need [the parts that are missing](#what-is-missing).

lobzique needs Ruby 3.3 or later. The released gem has precompiled binaries for Linux, macOS and Windows. On other platforms, installation needs a Rust toolchain.

### Seams

```ruby
# Gemfile
gem "lobzique"
```

There are three seams. Each is independent, but the Action Text seam is most useful together with the sanitizer.

**Sanitizer.** `sanitize`, `strip_tags`, `strip_links` and Action Text sanitize HTML with lobzique:

```ruby
# config/application.rb, after require "rails/all"
require "lobzique/sanitizer"

config.action_view.sanitizer_vendor = Lobzique::Sanitizer
config.action_text.sanitizer_vendor = Lobzique::Sanitizer
```

**Action Text content.** Action Text also parses stored rich text, to find attachments and to make plain text. This seam moves that work to lobzique:

```ruby
# config/application.rb, after require "rails/all"
require "lobzique/action_text"
```

**Tests.** `assert_dom`, `assert_select`, `css_select`, `response.parsed_body` and `rendered.html` parse HTML5 with lobzique:

```ruby
# test/test_helper.rb, after require "rails/test_help"
require "lobzique/rails_dom_testing"
```

The seams have these limits:

- **Class checks fail.** The nodes are `Lobzique::XML::Node`, not `Nokogiri::XML::Node`. A scrubber or a test that checks for a `Nokogiri::` class does not work. Neither does a scrubber that calls `Nokogiri::XML::Text.new`. Use `node.document.create_text_node` instead. An invalid selector raises `Lobzique::CSS::SyntaxError`.
- **HTML5 only.** The sanitizer always uses an HTML5 parser. If your app has `load_defaults` below 7.1, it uses an HTML4 sanitizer now, and its output can change. The test seam does not change tests that use `:html4`, or XML responses.
- **Fixed gem versions.** The sanitizer needs rails-html-sanitizer 1.7.1 or a later 1.7 version. The test seam needs rails-dom-testing 2.3. With other versions, `require` raises an error, because the seams use private parts of these gems.
- **Loofah.** Code that calls Loofah directly continues to use Nokogiri.

### Facade

```ruby
# Gemfile, in place of any gem "nokogiri" line
gem "lobzique-nokogiri"

%w[actionpack actiontext loofah rails-dom-testing rails-html-sanitizer].each do |name|
  override "nokogiri", with: "lobzique-nokogiri", in: name
end
```

The list must have each gem in your bundle that depends on `nokogiri`. If you miss one, Bundler stops and names it. `override` needs Bundler 4.1 or later. To update Bundler in your app, run `bundle update --bundler`.

In `lobzique-nokogiri`, `Nokogiri` and `Lobzique` are the same module. Class names and class checks work as before, and Rails and Loofah run without changes.

Read [the guide to the facade](facade/README.md) before you use it. It shows how to find the gems in your bundle that depend on Nokogiri.

## Where lobzique follows Nokogiri

The goal is the same result for the same call. This applies to:

- the class tree, method names, arguments and return values
- node identity, decorators and subclasses, which Loofah depends on
- the output of `to_html`, `to_xml` and `to_xhtml`, byte for byte
- CSS selectors, with Nokogiri's extensions, and XPath 1.0
- the tree of well-formed XML, and of XML with common errors
- XML canonicalization of documents and subtrees, which signatures use

lobzique also keeps many quirks of libxml2, where code can depend on them.

## Where it differs

The full list, with reasons, is in [docs/departures.md](docs/departures.md). These are the differences that you are most likely to see:

**HTML**

- lobzique keeps markup inside `<select>`, as the HTML standard does since 2025. Nokogiri removes most of it. Sanitized output differs only if you allow the `select` tag.
- `Nokogiri::HTML` and `Nokogiri::HTML4` use the HTML5 parser and write HTML5. The tree can differ, and there is no HTML 4.0 doctype. This applies to the facade only.
- CDATA sections in SVG and MathML become text. In Nokogiri, text next to such a section can come back as markup.
- Bytes that are invalid in the encoding of a page become U+FFFD. Nokogiri can raise an error, or stop at the invalid byte.
- `Node#line` is always 0 in HTML documents.

**XML**

- lobzique never loads external entities or external DTDs, and never loads a schema from the network. No option changes this.
- Entities that the document declares are always expanded, with a limit on the total size.
- After an error that is not common in real documents, the parser stops. libxml2 tries to continue in more cases. In both, `document.errors` has the error.
- `XML::Schema` follows XSD 1.0 where libxml2 does not. It rejects some schemas and documents that libxml2 accepts, and accepts some that libxml2 rejects.

**Both**

- Error messages have different text.

### What is missing

- XSLT, RELAX NG and XSD 1.1
- XInclude
- DTD validation and access to DTD declarations
- `HTML4::SAX`
- `Nokogiri::CSS.parse` and the CSS syntax tree
- `Slop`
- the namespace axis in XPath

On the facade, a call to one of these raises an error that names the missing part. Tell us in [#24](https://github.com/razumau/lobzique/issues/24) if you need one.

## How we test it

[docs/testing.md](docs/testing.md) has the details and the commands.

**We compare the results with Nokogiri.** A script gives the same input to Nokogiri and
to lobzique, and compares the trees, the output, and the results of selectors. It also
compares sanitized HTML with the output of `Rails::HTML5`, and the verdicts of XML
schemas. Each accepted difference is in [a list](test/differential/known.yml) with a reason. Any other difference fails CI. The
inputs are:

- the parser tests of browsers (web-platform-tests and html5lib)
- the attack inputs of DOMPurify, and the test data of Loofah
- the W3C XML conformance suite
- SAML messages, with random changes, and random schemas
- about 3,100 real web pages from Common Crawl, each week

Results without the web pages, in December 2026, against Nokogiri 1.20.0:

| Comparison | Cases | Accepted differences |
|---|---:|---:|
| HTML parsing and output | 10,191 | 66 |
| Sanitizing | 9,282 | 54 |
| Action Text content | 9,842 | 54 |
| XML | 2,757 | 120 |
| Schema validation | 15,742 | 194 |

Many of these inputs are deliberately strange, so these are not rates for normal
documents.

**We run the tests of other projects.** Test suites from Nokogiri, Loofah,
rails-html-sanitizer and rails-dom-testing run on lobzique in CI. So do the suites of
[the gems with the most downloads that depend on Nokogiri](docs/gem-suites.md), such as
Capybara, roo and ruby-saml, on the facade. Tests that we leave out have a written reason. We also ran these by hand:

- the suites of Campfire, Fizzy, Loomio and Lobsters, with
  [the same results as on Nokogiri](docs/app-suites.md)
- the suites of Action Text, Action View and Action Pack, with five more failures than
  on Nokogiri, all from tests that check for `Nokogiri::` classes

**We look for memory errors.** The core library is Rust code that forbids `unsafe`.
The binding to Ruby has a small amount of `unsafe` code, in one file. Some dependencies
also have `unsafe` code. CI runs the core with Miri and AddressSanitizer. It runs the
Ruby tests with AddressSanitizer and with `GC.stress`.

**We fuzz.** Fuzzers send random input to each parser, to the selectors and to the
schema validator. Two more fuzzers make random sequences of Ruby calls and compare the
exceptions with those of Nokogiri. Others check that processing time does not grow out
of proportion to the input. In CI, each fuzzer runs for only 60 seconds. We start longer
runs by hand.

### What the tests do not show

- **Time in production.** Tests do not replace years of use. Nokogiri and libxml2 have
  this, and lobzique does not.
- **Bugs in new code.** We wrote the XML parser, the canonicalizer, the schema validator,
  and the CSS and XPath engine for this library. HTML parsing uses
  [html5ever](https://github.com/servo/html5ever), from the Servo project.
- **Security.** Memory safety does not prevent logic errors. A sanitizer can let bad
  markup through, and a schema validator can accept a bad document. If you use lobzique
  for SAML or other authentication, include it in your own security review.
- **Real XML.** The comparison on real web pages covers HTML only. For XML, the inputs
  are conformance tests, test data and generated documents.
- **Output that we get wrong together with Nokogiri.** Where Nokogiri is the only
  reference, we copy its errors.
- **Memory leaks in the binding.** CI looks for leaks only in the core
  ([#16](https://github.com/razumau/lobzique/issues/16)).

## Documentation

- [The nokogiri facade](facade/README.md)
- [Differences from Nokogiri](docs/departures.md)
- [Testing](docs/testing.md), with the setup for development
- [Results of app test suites](docs/app-suites.md)
- [Test suites of gems](docs/gem-suites.md)
- [Architecture](docs/architecture.md)
- [XML](docs/xml.md): parsing, error recovery and schemas
- [API inventory](inventory/README.md): which parts of Nokogiri gems use
- [Open issues](https://github.com/razumau/lobzique/issues): known gaps and ideas

## License

lobzique is available under the [MIT License](LICENSE.txt). It contains code from
Nokogiri, also under the MIT License: see [LICENSE-NOKOGIRI.md](LICENSE-NOKOGIRI.md).

Everyone who takes part in the project is expected to follow the
[code of conduct](CODE_OF_CONDUCT.md).
