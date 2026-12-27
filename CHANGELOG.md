## [Unreleased]

- XML: `XML::Document.parse`, `XML()` and `XML.fragment`, `XML::Reader`,
  `XML::SAX`, `XML::Builder` and the HTML builders, `canonicalize`, and
  `XML::Schema` for XSD 1.0. The parser is lobzique's own, follows the
  specification and never loads anything external (`docs/xml.md`)
- The `nokogiri` facade covers XML too. What it leaves out of DTDs, XInclude,
  Slop and `Node#description` raises `NotImplementedError` with the reason
- `DTD#elements`, `#attributes`, `#keys` and `#each`, inherited from `Node` by
  mistake, are gone
- Follows Nokogiri 1.20.0, which is also the version of the facade: the HTML
  parser raises `ArgumentError` when clones of unclosed formatting elements take
  too much memory; `XML::DocumentFragment.parse` keeps top-level entity
  references; adding a node beside an `Attr` or in its place raises
  `ArgumentError` instead of `RuntimeError`

## [0.1.0] - 2026-10-25

- Initial release
