# frozen_string_literal: true

require_relative "harness"

module Differential
  # The xml mode (docs/xml.md): each document parsed with XML::Document.parse.
  # Well-formed ones are compared as the parse mode compares HTML, with
  # entities expanded on both sides. For the others only whether STRICT raises
  # is compared.
  class XMLHarness < Harness
    MODE = "xml"

    # These find IDs, which libxml2 also takes from the DTD.
    XPATHS = Harness::XPATHS.grep_v(/\Aid\(/).freeze

    def observe(root, kase)
      doc = root::XML(kase.input) { |options| options.strict.noent }
      tree = dump(root, doc)
      # libxml2's XPath finds comments and entities in the DTD.
      doc.internal_subset&.unlink
      nodes = queries(doc) + read(root, kase.input)
      {encoding: doc.encoding.to_s, version: doc.version, tree: tree, queries: nodes,
       selected: select(root, doc, SELECTORS) + evaluate(doc, XPATHS),
       xml: [doc.root.to_xml(encoding: "UTF-8"), doc.root.to_xhtml(encoding: "UTF-8")].map(&:b),
       # The last, because Nokogiri's can add a meta to the document
       html: [doc.root.to_html, doc.to_html(encoding: "UTF-8")].map(&:b).join("\n")}
    rescue root::XML::SyntaxError
      {error: "not well-formed"}
    end

    private

    READER_METHODS = %i[node_type name local_name prefix namespace_uri depth value value? lang base_uri
      empty_element? attributes? attribute_count attributes outer_xml inner_xml].freeze

    # What XML::Reader answers at each node.
    def read(root, input)
      root::XML::Reader.new(input) { |options| options.strict.noent }.map do |node|
        # Nokogiri's has the comments of the internal subset.
        methods = (node.node_type == root::XML::Reader::TYPE_DOCUMENT_TYPE) ? READER_METHODS - [:inner_xml] : READER_METHODS
        "reader: #{methods.map { "#{_1}=#{node.public_send(_1).inspect}" }.join(" ")}"
      end
    end

    # Nokogiri has nodes for the declarations of a DTD (ARCHITECTURE.md,
    # Departures).
    def children(node) = (node.type == Nokogiri::XML::Node::DTD_NODE) ? [] : super

    # The doctype and the declarations of each element are compared too.
    def describe(root, node)
      line = super
      return "#{line} #{node.external_id.inspect} #{node.system_id.inspect}" if node.type == root::XML::Node::DTD_NODE
      return line unless node.element?

      "#{line} #{node.namespace_definitions.map { [_1.prefix, _1.href] }}"
    end
  end
end
