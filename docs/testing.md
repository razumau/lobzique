# Testing

This page describes the checks and how to run them. The
[README](../README.md#how-we-test-it) has a summary, and says what the checks do not
show.

## Setup

`bundle exec rake` compiles the extension, runs the Ruby tests and lints. `mise tasks`
lists a short command for each check. `mise run check` also runs the Rust tests and
clippy.

Some checks need more tools:

```sh
rustup toolchain install nightly --component miri,rust-src
cargo install cargo-fuzz cargo-deny
```

Library code goes in `crates/lobzique-core`. This crate must not depend on Ruby, so
that Miri, AddressSanitizer and the fuzzers can run it without a Ruby VM.

## Behavior tests

Tests of API that Nokogiri also has are in a module. A `…Nokogiri` and a `…Lobzique`
test case include it, so each assertion also runs against Nokogiri. An assertion that
fails on Nokogiri is a wrong test.

`test/test_class_tree.rb` compares each constant under `Lobzique` with Nokogiri: its
ancestors, its value, and its presence in `inventory/contract.yml`.

`mise run test:facade` runs the facade in its own bundle. It runs the suites of
Nokogiri (XML), Loofah, rails-html-sanitizer and rails-dom-testing from
`test/fixtures`, without changes to the files. Each test that is left out has a reason
in `test/facade/`.

`test/xml/test_conformance.rb` runs the W3C XML conformance suite against the results
that the suite expects. `script/fetch_xmlconf` downloads the suite. The license of
some of its tests does not permit us to commit them.

## Safety checks

CI runs these checks on pull requests and on pushes to `main`, if the changes can affect
their result (see [What CI runs](#what-ci-runs)).

| Check | Command | What it finds |
| --- | --- | --- |
| Miri | `mise run miri` | undefined behavior in unsafe code, ours or that of dependencies |
| ASan (Rust) | `mise run asan` | memory errors and leaks in the core crate |
| ASan (Ruby) | CI only: ASan builds of Ruby exist only for Linux x64 | memory errors in the extension and at the Ruby boundary |
| GC.stress | `mise run test:gc-stress` | Ruby objects that Rust holds and the GC does not know about |
| Fuzzing | `mise run fuzz <target>` | panics and failed assertions on arbitrary input |
| Fuzzing the Ruby API | `mise run fuzz:ruby`, `mise run fuzz:ruby-xml` (Linux) | memory errors in the extension, GC and compaction errors, and exceptions that Nokogiri does not raise |
| cargo-deny | `mise run deny` | dependencies with RustSec advisories, licenses that are not allowed, crates from outside crates.io. This check also runs daily |

The GC.stress and Ruby fuzzing commands leave a special build in `lib/`. Run
`mise run compile` after them.

`rake test:stress` runs GC.stress on the build that is in `lib/`. Each test file runs in
its own process, and `STRESS_JOBS` sets how many run at the same time.

## What CI runs

`script/ci_jobs` maps the changed files to jobs. For example, a change in `docs/` runs
only the lint job, and a change in `lib/` does not run Miri. A file that no rule matches
runs all the jobs. If a job starts to read more files, update the rules.

A pull request is compared with its base branch. A push to `main` is compared with the
last commit on `main` that passed CI, so a check that failed runs again on the next push.
A tag or a manual run (`gh workflow run ci.yml`) runs all the jobs.

To see the jobs for your commits:

```sh
script/ci_jobs origin/main
```

## Fuzzing the core

Each entry point that takes untrusted input needs:

- a target in `fuzz/fuzz_targets/`
- a `[[bin]]` entry in `fuzz/Cargo.toml`
- a dictionary in `fuzz/<target>.dict`, if one helps

CI runs each target for 60 seconds. To start a long run:

```sh
gh workflow run fuzz.yml -f seconds=7200
```

CI also sets `-timeout=10 -malloc_limit_mb=512`, so a slow input or one very large
allocation is a failure.

Some inputs are slow but stay below the timeout. `html5_scaling` and `xml_scaling` look
for these. They repeat their input and count the work that the core does
(`lobzique_core::work`). They fail if the work grows faster than the input multiplied by
the depth of the tree.

`html5_round_trip` checks that serialized output parses to the same tree. If it does
not, an attacker can use the difference to get markup through a sanitizer (mutation
XSS).

## Fuzzing the Ruby API

The Rust targets do not reach the bindings or the Ruby code. `fuzz/ruby/api.rb` (HTML)
and `fuzz/ruby/xml.rb` (XML) do. They use
[Ruzzy](https://github.com/trailofbits/ruzzy) and an extension that is built with ASan.

`api.rb` makes random sequences of calls. The calls edit, copy, search, scrub and
serialize nodes, and run the GC and compaction between them. `xml.rb` does the same on
XML documents. It also covers `Reader`, SAX, `Schema` and `Builder`, with input in pieces
and in several encodings, and with handlers and IOs that raise.

A run fails on:

- a crash, an ASan report or a panic
- an exception that Nokogiri does not raise for the same calls on the same tree, unless
  it is in [departures.md](departures.md)
- sanitized output that changes when it is sanitized again or parsed again, if the output
  of `Rails::HTML5` does not

Nokogiri runs in a child process, and only to judge an input. The comparison stops where
the two trees start to differ. A new deliberate difference goes in `departure?` in
`fuzz/ruby/harness.rb`.

Ruzzy runs only on Linux. It needs nightly Rust, and clang with its sanitizer runtimes
(`libclang-rt-18-dev` on Ubuntu):

```sh
bundle config set --local with fuzz
CC=clang CXX=clang++ LDSHARED="clang -shared" LDSHAREDXX="clang++ -shared" \
  MAKE="make --environment-overrides" bundle install
bundle exec rake fuzz:ruby FUZZOPTS="-max_total_time=600 -fork=4"
```

Inputs that fail go to `fuzz/artifacts/ruby_api/` and `fuzz/artifacts/ruby_xml/`. To run
one again, first build the extension with `rake fuzz:ruby`. For an input of `ruby_xml`,
also set `RUBY_FUZZ_TARGET=xml`:

```sh
LD_PRELOAD=$(ruby -e 'require "ruzzy"; print Ruzzy::ASAN_PATH') ASAN_OPTIONS=detect_leaks=0:use_sigaltstack=0:detect_stack_use_after_return=0 \
  bundle exec fuzz/ruby/trace.rb fuzz/artifacts/ruby_api/crash-...
```

## Comparison with Nokogiri

`script/differential` gives the same input to Nokogiri and to lobzique, in one process.
Nokogiri is a development dependency. The version in `Gemfile.lock` is the reference,
and we review each change of that version.

Accepted differences go in `test/differential/known.yml` with a reason. The script fails
on a difference that is not in the list, and on an entry that no longer differs.

| Mode | Input | What it compares |
| --- | --- | --- |
| (default) | HTML from the fixtures and `cases.yml` | the tree, `to_html`, XML and XHTML output, and what selectors and XPath expressions find |
| `--mode sanitize` | the same, with the data of DOMPurify, the WPT sanitizer tests and Loofah | the output of `Rails::HTML5` and `Lobzique::Sanitizer` in six configurations: once, sanitized again, and parsed again |
| `--mode action_text` | the inputs of `sanitize`, and markup from the tests of Action Text | stored HTML, Trix HTML, plain text, attachments, galleries and links |
| `--mode html4` | documents as raw bytes | `document.encoding` and the decoded text |
| `--mode xml` | the W3C XML conformance suite and fixtures | the tree, `to_xml`, `to_html`, selectors, `XML::Reader`, `XML::SAX` and canonical forms |
| `--mode schema` | SAML messages, random changes to them, and random schemas with documents | whether the schema can be used, and the verdict |

CI runs all the modes together with the Ruby tests.

`Rails::HTML5` does not give stable output for every input when it sanitizes twice.
lobzique must be unstable for the same inputs only, apart from the known differences. The
report counts both.

For `schema`, `--rounds` sets the number of changed copies of each message, `--schemas`
the number of random schemas, and `--seed` the random seed.

### Real web pages

`--corpus crawl` uses a sample of about 3,100 pages from Common Crawl. CI runs the HTML
modes on it each week.

The pages are not in the repository. `test/differential/crawl.yml` has byte ranges of WARC
files with their SHA-256, and `script/fetch_crawl` downloads them into `tmp/crawl/`. If a
page shows a difference, write a small case for `cases.yml`. Do not copy the page.

## Suites of apps and gems

`mise run test:gems` runs the suites of the gems that most often bring Nokogiri into a
bundle, on Nokogiri and on the facade. A workflow that starts only by hand runs it too.
[gem-suites.md](gem-suites.md) describes it.

CI does not run these:

- `mise run measure:apps`: public Rails apps, on the seams and on the facade
- `mise run measure:rails`: Action Text, Action View and Action Pack
- `mise run measure:html4`: gems that use Nokogiri's HTML4 names

The results are in [app-suites.md](app-suites.md).
