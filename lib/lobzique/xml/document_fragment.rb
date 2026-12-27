# frozen_string_literal: true

# Adapted from Nokogiri 1.20.0, lib/nokogiri/xml/document_fragment.rb (MIT, see LICENSE-NOKOGIRI.md).

module Lobzique
  module XML
    class DocumentFragment < Node
      attr_reader :parse_options

      class << self
        # A fragment in a document of its own.
        def parse(tags, options_ = ParseOptions::DEFAULT_XML, options: options_, &block)
          new(XML::Document.new, tags, options: options, &block)
        end

        # The native node is made, wrapped and decorated first. `initialize`
        # then fills it. Subclasses override `initialize`.
        def new(document, ...) # :nodoc:
          instance = native_new(document)
          instance.send(:initialize, document, ...)
          instance
        end
      end

      def initialize(
        document, tags = nil,
        context_ = nil, options_ = ParseOptions::DEFAULT_XML,
        context: context_, options: options_
      ) # rubocop:disable Lint/MissingSuper
        return self unless tags # rubocop:disable Lint/ReturnInVoidContext

        options = ParseOptions.new(options) if Integer === options
        @parse_options = options
        yield options if block_given?

        children = if context
          context.parse(tags, options)
        else
          wrapper_doc = XML::Document.parse("<root>#{tags}</root>", nil, nil, options)
          self.errors = wrapper_doc.errors
          # lobzique: no XInclude nodes to skip
          Array(wrapper_doc.root&.children)
        end
        children.each { |child| child.parent = self }
      end

      # A copy in a copy of the document.
      def dup
        new_document = document.dup
        new_fragment = self.class.new(new_document)
        children.each do |child|
          child.dup(1, new_document).parent = new_fragment
        end
        new_fragment
      end

      def name
        "#document-fragment"
      end

      def to_s
        children.to_s
      end

      def to_html(*args)
        children.to_html(*args)
      end

      def to_xhtml(*args)
        children.to_xhtml(*args)
      end

      def to_xml(*args)
        children.to_xml(*args)
      end

      def css(*args)
        if children.any?
          children.css(*args) # 'children' is a smell here
        else
          NodeSet.new(document)
        end
      end

      def search(*rules)
        rules, handler, ns, binds = extract_params(rules)

        rules.inject(NodeSet.new(document)) do |set, rule|
          set + if Searchable::LOOKS_LIKE_XPATH.match?(rule)
            xpath(*[rule, ns, handler, binds].compact)
          else
            children.css(*[rule, ns, handler].compact) # 'children' is a smell here
          end
        end
      end

      alias_method :serialize, :to_s

      def errors
        document.errors
      end

      def errors=(things) # :nodoc:
        document.errors = things
      end

      def fragment(data)
        document.fragment(data)
      end

      def deconstruct
        children.to_a
      end
    end
  end
end
