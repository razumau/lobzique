# frozen_string_literal: true

# Adapted from Nokogiri 1.19.7, lib/nokogiri/xml/reader.rb (MIT, see LICENSE-NOKOGIRI.md).

module Lobzique
  module XML
    # A cursor that moves through an XML document, for reading it without
    # building its tree. #each can be called only once.
    #
    # A syntax error raises SyntaxError when the cursor gets there. The RECOVER
    # option is ignored.
    class Reader
      include Enumerable

      TYPE_NONE = 0
      TYPE_ELEMENT = 1
      TYPE_ATTRIBUTE = 2
      TYPE_TEXT = 3
      TYPE_CDATA = 4
      TYPE_ENTITY_REFERENCE = 5
      TYPE_ENTITY = 6
      TYPE_PROCESSING_INSTRUCTION = 7
      TYPE_COMMENT = 8
      TYPE_DOCUMENT = 9
      TYPE_DOCUMENT_TYPE = 10
      TYPE_DOCUMENT_FRAGMENT = 11
      TYPE_NOTATION = 12
      TYPE_WHITESPACE = 13
      TYPE_SIGNIFICANT_WHITESPACE = 14
      TYPE_END_ELEMENT = 15
      TYPE_END_ENTITY = 16
      TYPE_XML_DECLARATION = 17

      # A list of errors encountered while parsing
      attr_accessor :errors

      # The \XML source
      attr_reader :source

      alias_method :self_closing?, :empty_element?

      # +string_or_io+ is the document to parse. The block gets the ParseOptions.
      def self.new(
        string_or_io,
        url_ = nil, encoding_ = nil, options_ = ParseOptions::STRICT,
        url: url_, encoding: encoding_, options: options_
      )
        options = ParseOptions.new(options) if Integer === options
        yield options if block_given?

        if string_or_io.respond_to?(:read)
          return Reader.from_io(string_or_io, url, encoding, options.to_i)
        end

        Reader.from_memory(string_or_io, url, encoding, options.to_i)
      end

      private def initialize(source, url = nil, encoding = nil) # :nodoc:
        @source = source
        @errors = []
        @encoding = encoding
      end

      # The union of #attribute_hash and #namespaces
      def attributes
        attribute_hash.merge(namespaces)
      end

      # Yields the reader itself at each node.
      def each
        while (cursor = read)
          yield cursor
        end
      end
    end
  end
end
