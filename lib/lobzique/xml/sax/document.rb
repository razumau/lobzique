# frozen_string_literal: true

# Adapted from Nokogiri 1.19.7, lib/nokogiri/xml/sax/document.rb (MIT, see LICENSE-NOKOGIRI.md).

module Lobzique
  module XML
    module SAX
      # The methods that the parsers call. Subclasses override the ones they
      # need.
      #
      # Character references, the predefined entities and entities from the internal
      # subset are always expanded. External entities are never loaded. If
      # ParserContext#replace_entities is false, which is the default, #reference
      # is called too, after the content of an expanded entity and in place
      # of one that isn't loaded, and an ampersand in the value of an attribute
      # is +&#38;+.
      class Document
        # The \XML declaration. +encoding+ and +standalone+ (+"yes"+ or +"no"+)
        # are +nil+ if it doesn't have them.
        def xmldecl(version, encoding, standalone)
        end

        def start_document
        end

        # Called after an error too, unless the parser is a PushParser.
        def end_document
        end

        # +attrs+ has pairs of names and values, namespace definitions included.
        # Names have their prefixes.
        def start_element(name, attrs = [])
        end

        def end_element(name)
        end

        # +attrs+ has Parser::Attribute structs, and +ns+ the prefixes and URIs of the
        # namespace definitions. Calls #start_element unless it is overridden.
        def start_element_namespace(name, attrs = [], prefix = nil, uri = nil, ns = [])
          # Deal with SAX v1 interface
          name = [prefix, name].compact.join(":")
          attributes = ns.map do |ns_prefix, ns_uri|
            [["xmlns", ns_prefix].compact.join(":"), ns_uri]
          end + attrs.map do |attr|
            [[attr.prefix, attr.localname].compact.join(":"), attr.value]
          end
          start_element(name, attributes)
        end

        # Calls #end_element unless it is overridden.
        def end_element_namespace(name, prefix = nil, uri = nil)
          # Deal with SAX v1 interface
          end_element([prefix, name].compact.join(":"))
        end

        # Text. It can come in several calls.
        def characters(string)
        end

        # A reference to an entity. +content+ is +nil+ if it isn't loaded.
        def reference(name, content)
        end

        def comment(string)
        end

        def warning(string)
        end

        # An error. The parse goes on only after violations of Namespaces in \XML.
        def error(string)
        end

        def cdata_block(string)
        end

        def processing_instruction(name, content)
        end
      end
    end
  end
end
