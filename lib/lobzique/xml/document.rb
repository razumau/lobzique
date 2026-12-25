# frozen_string_literal: true

# Adapted from Nokogiri 1.19.7, lib/nokogiri/xml/document.rb (MIT, see LICENSE-NOKOGIRI.md).

require "pathname"

module Lobzique
  module XML
    class Document < Node
      # The xmlns keys #create_element treats as namespace definitions.
      NCNAME_START_CHAR = "A-Za-z_"
      NCNAME_CHAR = NCNAME_START_CHAR + "\\-\\.0-9"
      NCNAME_RE = /^xmlns(?::([#{NCNAME_START_CHAR}][#{NCNAME_CHAR}]*))?$/

      OBJECT_DUP_METHOD = Object.instance_method(:dup)
      OBJECT_CLONE_METHOD = Object.instance_method(:clone)
      private_constant :OBJECT_DUP_METHOD, :OBJECT_CLONE_METHOD

      class << self
        # Parse XML input from a String or IO object, and return a new XML::Document.
        def parse(
          string_or_io,
          url_ = nil, encoding_ = nil, options_ = XML::ParseOptions::DEFAULT_XML,
          url: url_, encoding: encoding_, options: options_
        )
          options = XML::ParseOptions.new(options) if Integer === options
          yield options if block_given?

          url ||= string_or_io.respond_to?(:path) ? string_or_io.path : nil

          if empty_doc?(string_or_io)
            if options.strict?
              raise XML::SyntaxError, "Empty document"
            else
              return encoding ? new.tap { |i| i.encoding = encoding } : new
            end
          end

          # lobzique: Nokogiri then processes XInclude, which is out of scope.
          if string_or_io.respond_to?(:read)
            if string_or_io.is_a?(Pathname)
              # resolve the Pathname to the file and open it as an IO object, see #2110
              string_or_io = string_or_io.expand_path.open
              url ||= string_or_io.path
            end

            read_io(string_or_io, url, encoding, options.to_i)
          else
            # read_memory pukes on empty docs
            read_memory(string_or_io, url, encoding, options.to_i)
          end
        end

        # lobzique: native in Nokogiri (xmlReadIO of libxml2).
        def read_io(io, url, encoding, options)
          read_memory(io.read.to_s, url, encoding, options)
        end

        private

        def empty_doc?(string_or_io)
          string_or_io.nil? ||
            (string_or_io.respond_to?(:empty?) && string_or_io.empty?) ||
            (string_or_io.respond_to?(:eof?) && string_or_io.eof?)
        end

        # lobzique: called by the parsers for an encoding that the core can't
        # decode. Nil for an unknown one. The proc takes the next bytes and
        # whether they are the last, and returns the text up to the first invalid
        # bytes and whether there were none.
        def decoder(encoding_name)
          encoding, = HTML4::EncodingReader.send(:open_decoder, encoding_name)
          return unless encoding
          return ->(bytes, _is_last) { [bytes, true] } if encoding == Encoding::UTF_8

          converter = Encoding::Converter.new(encoding, Encoding::UTF_8)
          lambda do |bytes, is_last|
            text = +""
            result = converter.primitive_convert(bytes, text, nil, nil, partial_input: !is_last)
            [text, result == :finished || result == :source_buffer_empty]
          end
        end
      end

      attr_accessor :errors
      attr_accessor :namespace_inheritance

      # lobzique: native in Nokogiri (URL of libxml2). The parsers keep it
      # in @url, as the HTML5 parser of Nokogiri does.
      attr_reader :url

      # Every way of making a document runs this, parsing included,
      # so that subclasses (the ones of Loofah) can extend it with `super`.
      def initialize(*args) # rubocop:disable Lint/MissingSuper
        @errors = []
        @decorators = nil
        @namespace_inheritance = false
      end

      # A copy of the document, with its whole tree unless +level+ is 0.
      def dup(level = 1)
        copy = OBJECT_DUP_METHOD.bind_call(self)
        copy.initialize_copy_with_args(self, level)
      end

      def clone(level = 1)
        copy = OBJECT_CLONE_METHOD.bind_call(self)
        copy.initialize_copy_with_args(self, level)
      end

      # An element named +name+. Each argument is a Hash of attributes and
      # namespace definitions or the element's content; the block gets
      # the element first.
      def create_element(name, *contents_or_attrs, &block)
        elm = XML::Element.new(name, self, &block)
        contents_or_attrs.each do |arg|
          case arg
          when Hash
            arg.each do |k, v|
              key = k.to_s
              if key =~ NCNAME_RE
                ns_name = Regexp.last_match(1)
                elm.add_namespace_definition(ns_name, v)
              else
                elm[k.to_s] = v.to_s
              end
            end
          else
            elm.content = arg
          end
        end
        if (ns = elm.namespace_definitions.find { |n| n.prefix.nil? || (n.prefix == "") })
          elm.namespace = ns
        end
        elm
      end

      def create_text_node(string, &block)
        Text.new(string.to_s, self, &block)
      end

      def create_cdata(string, &block)
        CDATA.new(self, string.to_s, &block)
      end

      def create_comment(string, &block)
        Comment.new(self, string.to_s, &block)
      end

      def name
        "document"
      end

      def document
        self
      end

      # The namespaces in scope anywhere in the document, by the names of their
      # definitions. Of those with the same prefix the last one is there.
      #
      # lobzique: Nokogiri's asks for //namespace::*, an axis that XPath here lacks.
      def collect_namespaces
        xpath("//*").each_with_object({}) do |element, hash|
          element.namespace_scopes.each do |ns|
            hash[["xmlns", ns.prefix].compact.join(":")] = ns.href if ns.prefix != "xml"
          end
        end
      end

      # The modules extended into every node and node set of this document,
      # by the class they apply to.
      def decorators(key)
        @decorators ||= {}
        @decorators[key] ||= []
      end

      def decorate(node)
        return unless @decorators

        @decorators.each do |klass, list|
          next unless node.is_a?(klass)

          list.each { |mod| node.extend(mod) }
        end
      end

      alias_method :to_xml, :serialize

      def namespaces
        root ? root.namespaces : {}
      end

      # A DocumentFragment of this document, parsed in the context of its root.
      def fragment(tags = nil)
        DocumentFragment.new(self, tags, root)
      end

      # lobzique: Nokogiri also undefines line, which is not defined here.
      undef_method :swap, :parent, :namespace, :default_namespace=
      undef_method :add_namespace_definition, :attributes
      undef_method :namespace_definitions, :add_namespace

      def add_child(node_or_tags)
        raise "A document may not have multiple root nodes." if root && root.name != "nokogiri_text_wrapper" && !(node_or_tags.comment? || node_or_tags.processing_instruction?)

        node_or_tags = coerce(node_or_tags)
        if node_or_tags.is_a?(XML::NodeSet)
          raise "A document may not have multiple root nodes." if node_or_tags.size > 1

          super(node_or_tags.first)
        else
          super
        end
      end
      alias_method :<<, :add_child

      # lobzique: Nokogiri returns CSS::XPathVisitor::DoctypeConfig::XML,
      # which is this symbol. CSS::Selector takes it.
      def xpath_doctype
        :xml
      end

      def deconstruct_keys(keys)
        {root: root}
      end

      private

      IMPLIED_XPATH_CONTEXTS = ["//"].freeze # :nodoc:

      def inspect_attributes
        [:name, :children]
      end
    end
  end
end
