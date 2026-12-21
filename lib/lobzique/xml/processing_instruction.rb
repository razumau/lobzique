# frozen_string_literal: true

# Adapted from Nokogiri 1.19.7, lib/nokogiri/xml/processing_instruction.rb (MIT, see LICENSE-NOKOGIRI.md).

module Lobzique
  module XML
    class ProcessingInstruction < Node
      def initialize(document, name, content)
        super(document, name)
      end
    end
  end
end
