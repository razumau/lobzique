## [Unreleased]

- `Node#line` returns the line of the node in HTML documents. It was always 0.

## [0.2.0] - 2026-12-28

- XML: `XML::Document.parse`, `XML()` and `XML.fragment`, `XML::Reader`, `XML::SAX`, `XML::Builder` and the HTML builders, `canonicalize`, and `XML::Schema` for XSD 1.0. The parser is lobzique's own, follows the specification and never loads anything external (`docs/xml.md`).
- The `nokogiri` facade covers XML too. What it leaves out of DTDs, XInclude, Slop and `Node#description` raises `NotImplementedError` with the reason.
- `DTD#elements`, `#attributes`, `#keys` and `#each`, inherited from `Node` by mistake, are gone.
- Follows Nokogiri 1.20.0.

## [0.1.0] - 2026-10-25

- Initial release
