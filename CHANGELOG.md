## [Unreleased]

- The HTML parser copies the selected option of a `<select>` into its `<selectedcontent>` elements, as the HTML standard does. Before, they stayed empty (#22).
- On the facade, `gem "nokogiri"` works after the facade is loaded, so the XML part of representable loads (#33).
- In an HTML document, an element put in the XHTML namespace by `add_namespace_definition`, `namespace=` or a copy from an XML document shows it in `namespace`, as on Nokogiri. Before, `namespace` was `nil`, and sanitize could keep an element that it removes on Nokogiri (#31).
- The facade has `Nokogiri::Gumbo`, with `DEFAULT_MAX_TREE_DEPTH` and the other limits (#32).
- `XML::Schema` loads only the first schema that is imported for a namespace, and the main one for its own, as Nokogiri does. A later import is a warning. Before, two copies of a schema made it raise (#30).

## [0.3.0] - 2026-12-28

- The facade is on RubyGems.org as `lobzique-nokogiri`. It replaces the `nokogiri` gem through Bundler's `override`, needs Bundler 4.1 and does not need a Rust toolchain (`facade/README.md`).
- The gem named `nokogiri` in the repository is gone, so `gem "nokogiri", git: "https://github.com/razumau/lobzique"` does not work any more.

## [0.2.0] - 2026-12-28

- XML: `XML::Document.parse`, `XML()` and `XML.fragment`, `XML::Reader`, `XML::SAX`, `XML::Builder` and the HTML builders, `canonicalize`, and `XML::Schema` for XSD 1.0. The parser is lobzique's own, follows the specification and never loads anything external (`docs/xml.md`).
- The `nokogiri` facade covers XML too. What it leaves out of DTDs, XInclude, Slop and `Node#description` raises `NotImplementedError` with the reason.
- `DTD#elements`, `#attributes`, `#keys` and `#each`, inherited from `Node` by mistake, are gone.
- Follows Nokogiri 1.20.0.

## [0.1.0] - 2026-10-25

- Initial release
