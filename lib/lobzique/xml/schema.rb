# frozen_string_literal: true

# Adapted from Nokogiri 1.19.7, lib/nokogiri/xml/schema.rb (MIT, see LICENSE-NOKOGIRI.md).

module Lobzique
  module XML
    class << self
      # Convenience method for Lobzique::XML::Schema.new
      def Schema(...)
        Schema.new(...)
      end
    end

    # Validates documents against an XSD 1.0 schema.
    #
    #   schema = Lobzique::XML::Schema.new(File.read(XSD_FILE))
    #   schema.validate(Lobzique::XML::Document.parse(File.read(XML_FILE)))
    #
    # lobzique: nothing is loaded from the network, with or without NONET.
    class Schema
      # The errors found while parsing the schema
      attr_accessor :errors

      # The options used to parse the schema
      attr_accessor :parse_options

      # +input+ is a String or an IO.
      def self.new(input, parse_options_ = ParseOptions::DEFAULT_SCHEMA, parse_options: parse_options_)
        from_document(Lobzique::XML::Document.parse(input), parse_options)
      end

      # Convenience method for Lobzique::XML::Schema.new
      def self.read_memory(...)
        new(...)
      end

      # The errors found in +input+, an XML::Document or the name of a file.
      def validate(input)
        if input.is_a?(Lobzique::XML::Document)
          validate_document(input)
        elsif File.file?(input)
          validate_file(input)
        else
          raise ArgumentError, "Must provide #{Lobzique::XML::Document} or the name of an existing file"
        end
      end

      def valid?(input)
        validate(input).empty?
      end
    end
  end
end
