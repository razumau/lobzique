# Test suites of apps and Rails on lobzique

These suites run by hand, not in CI. Each suite runs first on Nokogiri, as checked out,
and then on lobzique.

`mise run measure:apps` (`script/apps`) runs the apps, in each mode that applies. The
versions are in `script/inventory/apps.tsv`. Postgres runs in Docker.

## Seam mode

lobzique in the Gemfile and both `sanitizer_vendor`s set in
`config/application.rb`, as the README says. Both runs give the same
results for every app:

- Campfire renders Action Text, and its content filters and Opengraph
  metadata sanitize with `ActionText::ContentHelper.sanitizer.class`.
  649 runs, 3923 assertions, no failures and one skip, Ruby 4.0.10. DNS is
  answered locally in all runs, because Campfire's SSRF guard resolves hosts
  before WebMock stubs the request.
- Fizzy renders Action Text and scrubs it with its own Loofah
  scrubber. 1809 tests, 6894 assertions, all pass, Ruby 4.0.9. Its
  initializer adds tags to `Rails::HTML5::SafeListSanitizer.allowed_tags`.
  The vendor's class had its own lists and dropped `<table>` in
  `sanitize`; no test noticed, because Fizzy never calls `sanitize`
  and copies the lists into `ActionText::ContentHelper` itself. The
  vendor now reads and writes Rails' lists.
- Loomio calls `strip_tags`, `sanitize` in mailers and
  `ActionView::Base.full_sanitizer`; its rich text goes through
  `Rails::Html::WhiteListSanitizer` directly and stays on Loofah. 3540
  runs, 35387 assertions, the same 86 failures in both runs: they need
  the built Vue client or `node`. Ruby 4.0.9.

## Facade mode

The app's nokogiri replaced with `gem "nokogiri", path:` to this repository,
and nothing else changed. A check before the suite makes sure `Nokogiri` is
lobzique.

- Lobsters calls `Nokogiri::HTML` and `Nokogiri::HTML5.fragment` on
  rendered Markdown and fetched pages, and never a sanitizer vendor, so
  seam mode changes nothing for it. 899 examples, the same one failure
  in both runs (`user_administration_spec`, banning). Its feature specs
  run on Capybara's rack_test driver, which works on the facade.
  `css_widely_available_spec` is left out: it downloads browser data
  when it loads.
- Fizzy: 1809 tests, 6894 assertions, all pass in both runs.
- Campfire: 649 runs, 3923 assertions, no failures and one skip in both
  runs. `Users::AvatarsControllerTest` needs the XML parser:
  `assert_select "text"` on the SVG avatar makes Action Dispatch parse the
  response with `Nokogiri::XML::Document.parse`, as it does for any media
  type ending in `xml`.
- DocuSeal isn't run. It loads a pdfium build of its own, published for
  Linux only, and its one `sanitize` call is reached only from Chrome
  system specs that need its JS build.
- Loomio has XML gems, so it is a seam-mode app.

## Rails

`mise run measure:rails` (`script/rails`) runs the suites of Action Text, Action View
and Action Pack, at the Rails version in `Gemfile.lock`. "lobzique" is the sanitizer
vendor and the two other seams.

Action View and Action Pack use HTML4 by default in their own tests, so they also run on
Nokogiri with HTML5. Compare lobzique with that column. Results on Rails 8.1.4.1:

| suite | runs | Nokogiri | Nokogiri, HTML5 | lobzique |
|---|---:|---|---|---|
| actiontext | 118 | 1 error | – | 1 error |
| actionview | 3205 | 0 | 0 | 1 failure |
| actionpack | 4138 | 0 | 1 failure | 5 failures |

- The error in actiontext is `JavascriptPackageTest`, which needs yarn.
- The failure with HTML5 on both libraries is `CollectionCacheTest`. It expects the tree
  of libxml2.
- The other five failures check for Nokogiri's classes. This is a
  [limit of the seams](../README.md#seams).

## Gems

We ran the suites of these XML gems by hand on the facade, one time each. No script
repeats this yet ([#25](https://github.com/razumau/lobzique/issues/25)).

- Same results as on Nokogiri: inline_svg, creek, roo, rubyXL, nori, multi_xml,
  sax-machine, simple_xlsx_reader, fog-xml, akami, ruby-saml, samlr, caxlsx, and the
  Nokogiri backends of ActiveSupport's `XmlMini`
- representable: one more failure, a test that parses XML with end tags that do not match
- saml_idp: the same results with schema validation turned off on both sides. We have not
  run it again since `XML::Schema` was added
- activemerchant (CyberSource tests): the same results, except for 10 tests that validate
  against an XSD. We have not run these again since `XML::Schema` was added
