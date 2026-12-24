# frozen_string_literal: true

# Adapted from Nokogiri 1.19.7, lib/nokogiri/xml/sax/push_parser.rb (MIT, see LICENSE-NOKOGIRI.md).

module Lobzique
  module XML
    module SAX
      # Parses a document that the caller writes piece by piece. Each write calls
      # the methods of #document for what is complete.
      #
      #   parser = PushParser.new(handler)
      #   parser << "<div>hello<"
      #   parser << "/div>"
      #   parser.finish
      class PushParser
        # The SAX::Document whose methods are called
        attr_accessor :document

        def initialize(doc = XML::SAX::Document.new, file_name = nil, encoding = "UTF-8")
          @document = doc
          @encoding = encoding
          @sax_parser = XML::SAX::Parser.new(doc)

          ## Create our push parser context
          initialize_native(@sax_parser, file_name)
        end

        # Raises XML::SyntaxError at a fatal error and at each write after it,
        # unless #options has RECOVER.
        def write(chunk, last_chunk = false)
          native_write(chunk, last_chunk)
        end
        alias_method :<<, :write

        # There is no more input. Calls #end_document.
        def finish
          write("", true)
        end
      end
    end
  end
end
