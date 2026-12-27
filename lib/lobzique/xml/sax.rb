# frozen_string_literal: true

# Adapted from Nokogiri 1.19.7, lib/nokogiri/xml/sax.rb (MIT, see LICENSE-NOKOGIRI.md).

module Lobzique
  module XML
    # Parsers that build no tree: they call the methods of a SAX::Document
    # as they read. SAX::Parser reads a string or an IO, and SAX::PushParser what
    # it is given piece by piece.
    #
    #   class Titles < Lobzique::XML::SAX::Document
    #     def start_element(name, attributes = [])
    #       puts "#{name} started"
    #     end
    #   end
    #
    #   Lobzique::XML::SAX::Parser.new(Titles.new).parse(File.open("feed.xml"))
    module SAX
    end
  end
end

require_relative "sax/document"
require_relative "sax/parser_context"
require_relative "sax/parser"
require_relative "sax/push_parser"
