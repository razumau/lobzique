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
      has_doctype = !doc.internal_subset.nil?
      # libxml2's XPath finds comments and entities in the DTD.
      doc.internal_subset&.unlink
      nodes = queries(doc) + read(root, kase.input) + sax(root, kase.input, has_doctype)
      {encoding: doc.encoding.to_s, version: doc.version, tree: tree, queries: nodes,
       selected: select(root, doc, SELECTORS) + evaluate(doc, XPATHS),
       xml: [doc.root.to_xml(encoding: "UTF-8"), doc.root.to_xhtml(encoding: "UTF-8")].map(&:b),
       c14n: canonicalize(root, doc),
       # The last, because Nokogiri's can add a meta to the document
       html: [doc.root.to_html, doc.to_html(encoding: "UTF-8")].map(&:b).join("\n")}
    rescue root::XML::SyntaxError
      {error: "not well-formed"}
    end

    def explain(result)
      return super if result.expected[:error] || result.actual[:error]

      pairs = result.expected[:c14n].zip(result.actual[:c14n])
      super + pairs.flat_map { |(name, a), (_, b)| byte_difference(name, a, b) }
    end

    private

    C14N_MODES = {"C14N 1.0" => [:XML_C14N_1_0, nil], "C14N 1.1" => [:XML_C14N_1_1, nil],
                  "exclusive C14N" => [:XML_C14N_EXCLUSIVE_1_0, nil],
                  "exclusive C14N with prefixes" => [:XML_C14N_EXCLUSIVE_1_0, ["#default", "a", "b", "ds", "saml"]]}.freeze

    # The canonical forms of the document and of its first elements, which
    # Nokogiri canonicalizes in quadratic time.
    def canonicalize(root, doc)
      [doc, *doc.xpath("//*").first(8)].flat_map do |node|
        C14N_MODES.map do |name, (mode, prefixes)|
          canonical = begin
            node.canonicalize(root::XML.const_get(mode), prefixes, true)
          rescue RuntimeError
            "raises RuntimeError"
          end
          ["#{name} of #{node.path}", canonical.b]
        end
      end
    end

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

    SAX_METHODS = %i[xmldecl start_document end_document start_element_namespace end_element_namespace
      characters comment cdata_block processing_instruction].freeze

    # The calls of XML::SAX::Parser. Adjacent text is joined, since both can split
    # it.
    def sax(root, input, has_doctype)
      calls = []
      handler = Class.new(root::XML::SAX::Document) do
        SAX_METHODS.each do |name|
          define_method(name) do |*args|
            next calls.last[1] += args.first if name == :characters && calls.last.first == name

            calls << [name, *args.map { |arg| arg.is_a?(Array) ? arg.map(&:to_a) : arg }]
          end
        end
      end
      root::XML::SAX::Parser.new(handler.new).parse(input) { _1.replace_entities = true }
      if has_doctype
        # Nokogiri's has the comments and processing instructions of the DTD.
        in_prolog = calls.take_while { _1.first != :start_element_namespace }
        calls -= in_prolog.select { %i[comment processing_instruction].include?(_1.first) }
      end
      calls.map { "sax: #{_1.inspect}" }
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
