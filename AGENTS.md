# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

lobzique is a Ruby gem with a Rust extension that reimplements the subset of Nokogiri's HTML API that Rails and its HTML dependencies (Loofah, rails-html-sanitizer, rails-dom-testing, Action Text) use, so libxml2 drops out of Rails' path. It also parses XML (`XML::Document.parse`, `XML()`, `XML.fragment`, `XML::Reader`, `XML::SAX`) builds it (`XML::Builder`), canonicalizes it (`canonicalize`) and validates it (`XML::Schema`, XSD 1.0). `docs/architecture.md` describes how the code is built and the design decisions (seams and facade, HTML4 names parsing as HTML5, XPath). `docs/xml.md` has those for XML, and `docs/departures.md` lists every deliberate difference from Nokogiri. Read them before any design work. Gaps and ideas are GitHub issues.

The README is for people who decide whether to use the library: keep implementation details in `docs/`. Write docs in short, active sentences (ASD-STE100 where it fits), and state limits plainly.

## Commands

Ruby 3.3 (`mise.toml`, `.ruby-version`); CI also tests 3.4, 4.0 and 4.1.
`mise.toml` wraps the rake and cargo commands as tasks (`mise tasks` lists them):

```sh
mise run check            # compile, Ruby tests, standard, core crate tests, clippy
mise run test             # compile + Minitest
N=test_name mise run test # tests matching a name, in every file (Minitest 6 ignores TEST=)
bundle exec ruby -Ilib:test test/html5/test_parsing.rb -n test_name   # one file, after mise run compile
mise run test:facade      # the nokogiri facade (facade/, the lobzique-nokogiri gem) in its own bundle, test/facade/Gemfile
mise run test:gems [--lock] [gem ...]   # suites of gems that depend on nokogiri, on Nokogiri and on the facade (docs/gem-suites.md)
mise run test:rust        # core crate tests; one test: cargo test -p lobzique-core <name>
mise run deny             # cargo-deny: advisories, licenses, sources (deny.toml)
mise run lint             # standard and clippy (lint:fix autofixes standard)
mise run test:gc-stress   # dev build with rb-sys gc-stress + GC.stress per test
mise run miri             # nightly
mise run asan             # nightly, core crate only
mise run fuzz <target> [-max_total_time=60 ...]   # nightly + cargo-fuzz; targets in fuzz/fuzz_targets/
mise run fuzz:ruby [-max_total_time=60 ...]       # the Ruby API under ASan with Ruzzy (fuzz/ruby/); Linux, see docs/testing.md
mise run fuzz:ruby-xml [-max_total_time=60 ...]   # the same for the XML API
mise run progress         # how much of inventory/contract.yml is defined (progress:missing lists gaps)
mise run fixtures:verify  # checksum test/fixtures, as CI does
mise run differential [--mode xml|schema|html4|sanitize|action_text] [--corpus crawl] [--only REGEXP]   # compare with Nokogiri (docs/testing.md)
mise run xmlconf:fetch    # download the W3C XML conformance suite into tmp/xmlconf/ (its tests skip without it)
mise run crawl:fetch      # download the pinned Common Crawl sample into tmp/crawl/
mise run measure:html4 [suite ...]   # HTML4 users' suites with the HTML4 names on gumbo
mise run measure:apps [--mode seam|facade] [app ...]   # app suites on the seams and on the nokogiri facade (docs/app-suites.md)
mise run measure:rails [suite ...]   # Rails components' suites on Nokogiri and on lobzique (docs/app-suites.md)
```

`test:gc-stress`, `fuzz:ruby` and `fuzz:ruby-xml` leave a special build in `lib/`, and `measure:apps` a build for Ruby 4.0; run `mise run compile` afterwards. `docs/testing.md` has the full table of safety checks (Miri, ASan for Rust and Ruby, GC.stress, fuzzing) and their local setup.

## Architecture

Details are in `docs/architecture.md`, deliberate departures from Nokogiri in `docs/departures.md`.

- `lib/lobzique/`: Nokogiri's Ruby layer, ported file for file (same paths, classes, methods). Ported files name their Nokogiri source in the header; every change to ported code carries a `# lobzique:` comment. Don't design new Ruby APIs and alias Nokogiri names onto them.
- `ext/lobzique`: magnus bindings only, built by rb_sys (`extconf.rb`) into `lib/lobzique/lobzique.{bundle,so}`. Defines the native methods Nokogiri's C extension defines, with the same names, arity and visibility; files mirror `lib/lobzique/` (`xml/node.rb` ↔ `src/xml/node.rs`). The `gc-stress` Cargo feature is what `rake test:gc_stress` turns on.
- `crates/lobzique-core`: all library logic, `#![forbid(unsafe_code)]`, an index-based arena DOM. HTML is parsed by html5ever (`src/html5/`), XML by our own parser (`src/xml/`: `input`, `tokenizer` and `dtd`, then `parse` into the arena, or `reader` and `sax` without one; input can come in pieces), which follows the spec rather than libxml2's error recovery and never loads anything external. Both share `src/dom/`, so a DOM change must hold for HTML and XML documents and for nodes moved between them. Must not depend on Ruby (magnus/rb-sys), so Miri, ASan and fuzzers run it without a Ruby VM.
- `fuzz/`: its own Cargo workspace (nightly-only; the main workspace builds on stable). Every entry point that takes untrusted input needs a target in `fuzz/fuzz_targets/` plus a `[[bin]]` in `fuzz/Cargo.toml`; CI fuzzes each for 60s. `fuzz/ruby/api.rb` (HTML) and `xml.rb` fuzz the Ruby API with Nokogiri as the oracle; a new deliberate departure from Nokogiri that they trip on goes in `departure?` in `harness.rb`.
- Behavior tests for Nokogiri-compatible API go in a module included by a `…Nokogiri` and a `…Lobzique` test case (see `test/xml/test_object_model.rb`), so each assertion is checked against Nokogiri too.

## Test fixtures and inventory

- `test/fixtures/` is third-party upstream data (html5lib-tests, WPT, DOMPurify, and Nokogiri/Loofah/Rails Minitest files) kept byte-for-byte and checksum-verified in CI. Never edit it by hand: change `test/fixtures/sources.yml` and run `script/fetch_fixtures`. The `.rb` files there are contracts to port, not tests; Rake, standard and `CLEAN` all exclude the directory. `test/fixtures/README.md` describes each format. Prefer this existing data over synthetic test inputs for anything larger than a unit test.
- The W3C XML conformance suite is not in `test/fixtures`: the licence of James Clark's cases forbids redistributing them unpacked. `script/fetch_xmlconf` puts it in `tmp/xmlconf/`, for `test/xml/test_conformance.rb` and `script/differential --mode xml`.
- `inventory/` is the API contract from phase 1. `contract.yml` and `summary.md` are generated by `script/inventory/aggregate.rb`; scope decisions go in `inventory/scope.yml`. `inventory/README.md` explains the method and how to regenerate. `inventory/raw/` (~2 GB of checkouts and traces) is gitignored.
- `test/differential/` is the harness that runs Nokogiri and lobzique on the same inputs. Its corpora are `test/fixtures`, xmlconf (`--mode xml`) and a Common Crawl sample that is pinned in `crawl.yml` and never committed. Accepted differences go in `known.yml` with a reason. A divergence found on a crawled page becomes a small hand-written case, not a copy of the page.
- The repo is public: evidence in the inventory, docs and tests comes only from public gems and apps (`script/inventory/apps.tsv`). Don't add anything about private apps.

## Code style and comments

Leave comments only for non-obvious decisions. Comments should be terse. They are read together with code, and good names for variables and methods are better than whole sentences in comments.
