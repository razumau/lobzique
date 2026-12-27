# frozen_string_literal: true

# Adapted from Nokogiri 1.19.7, lib/nokogiri/xml/dtd.rb (MIT, see LICENSE-NOKOGIRI.md).

module Lobzique
  module XML
    class DTD < Node
      undef_method :attribute_nodes
      undef_method :values
      undef_method :content
      undef_method :namespace
      undef_method :namespace_definitions
      undef_method :line
      undef_method :line=
      # lobzique: Nokogiri redefines these over the declarations of the DTD,
      # which have no nodes here. Node's would fail or return something else.
      undef_method :attributes
      undef_method :elements
      undef_method :keys
      undef_method :each

      def html_dtd?
        name.casecmp("html").zero?
      end

      def html5_dtd?
        html_dtd? &&
          external_id.nil? &&
          (system_id.nil? || system_id == "about:legacy-compat")
      end
    end
  end
end
