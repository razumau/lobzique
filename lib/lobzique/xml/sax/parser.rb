# frozen_string_literal: true

# Adapted from Nokogiri 1.19.7, lib/nokogiri/xml/sax/parser.rb (MIT, see LICENSE-NOKOGIRI.md).

module Lobzique
  module XML
    module SAX
      # Parses a string, an IO or a file and calls the methods of #document. An IO
      # is read as the parse goes on.
      class Parser
        include Lobzique::ClassResolver

        class Attribute < Struct.new(:localname, :prefix, :uri, :value) # standard:disable Style/StructInheritance
        end

        ENCODINGS = { # :nodoc:
          "NONE" => 0, # No char encoding detected
          "UTF-8" => 1, # UTF-8
          "UTF16LE" => 2, # UTF-16 little endian
          "UTF16BE" => 3, # UTF-16 big endian
          "UCS4LE" => 4, # UCS-4 little endian
          "UCS4BE" => 5, # UCS-4 big endian
          "EBCDIC" => 6, # EBCDIC uh!
          "UCS4-2143" => 7, # UCS-4 unusual ordering
          "UCS4-3412" => 8, # UCS-4 unusual ordering
          "UCS2" => 9, # UCS-2
          "ISO-8859-1" => 10, # ISO-8859-1 ISO Latin 1
          "ISO-8859-2" => 11, # ISO-8859-2 ISO Latin 2
          "ISO-8859-3" => 12, # ISO-8859-3
          "ISO-8859-4" => 13, # ISO-8859-4
          "ISO-8859-5" => 14, # ISO-8859-5
          "ISO-8859-6" => 15, # ISO-8859-6
          "ISO-8859-7" => 16, # ISO-8859-7
          "ISO-8859-8" => 17, # ISO-8859-8
          "ISO-8859-9" => 18, # ISO-8859-9
          "ISO-2022-JP" => 19, # ISO-2022-JP
          "SHIFT-JIS" => 20, # Shift_JIS
          "EUC-JP" => 21, # EUC-JP
          "ASCII" => 22 # pure ASCII
        }
        REVERSE_ENCODINGS = ENCODINGS.invert # :nodoc:
        deprecate_constant :ENCODINGS

        # The Lobzique::XML::SAX::Document whose methods are called
        attr_accessor :document

        # The encoding of the input, or +nil+ if the document tells it
        attr_accessor :encoding

        def initialize(doc = Lobzique::XML::SAX::Document.new, encoding = nil)
          @encoding = encoding
          @document = doc
          @warned = false

          initialize_native
        end

        # Parses a string or an IO. The block gets the ParserContext.
        def parse(input, &block)
          if input.respond_to?(:read) && input.respond_to?(:close)
            parse_io(input, &block)
          else
            parse_memory(input, &block)
          end
        end

        def parse_io(io, encoding = @encoding)
          ctx = related_class("ParserContext").io(io, encoding)
          yield ctx if block_given?
          ctx.parse_with(self)
        end

        def parse_memory(input, encoding = @encoding)
          ctx = related_class("ParserContext").memory(input, encoding)
          yield ctx if block_given?
          ctx.parse_with(self)
        end

        def parse_file(filename, encoding = @encoding)
          raise ArgumentError, "no filename provided" unless filename
          raise Errno::ENOENT unless File.exist?(filename)
          raise Errno::EISDIR if File.directory?(filename)

          ctx = related_class("ParserContext").file(filename, encoding)
          yield ctx if block_given?
          ctx.parse_with(self)
        end
      end
    end
  end
end
