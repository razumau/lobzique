# frozen_string_literal: true

# Adapted from Nokogiri 1.19.7, lib/nokogiri/xml/entity_reference.rb (MIT, see LICENSE-NOKOGIRI.md).

module Lobzique
  module XML
    # lobzique: a reference to an entity that is not loaded. Others are expanded
    # by the parser.
    class EntityReference < Node
      def children
        NodeSet.new(document)
      end

      def inspect_attributes
        [:name]
      end
    end
  end
end
