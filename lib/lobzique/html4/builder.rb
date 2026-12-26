# frozen_string_literal: true

# Adapted from Nokogiri 1.19.7, lib/nokogiri/html4/builder.rb (MIT, see LICENSE-NOKOGIRI.md).

module Lobzique
  module HTML4
    # XML::Builder for an HTML4::Document
    class Builder < Lobzique::XML::Builder
      # Convert the builder to HTML
      def to_html
        @doc.to_html
      end
    end
  end
end
