# frozen_string_literal: true

# lobzique's own: the entry points of Nokogiri to what lobzique leaves out
# (plan.md, "Out", and docs/xml.md). Without this file they fail with NoMethodError
# or an uninitialized constant. On the facade, nothing before that says Nokogiri
# is not there: Bundler, VERSION and uses_libxml? all answer as Nokogiri.
# These methods raise NotImplementedError, and the constants raise NameError,
# with a message that says so.

module Nokogiri
  module Facade
    module Unsupported
      def self.message(name, feature)
        "#{name} isn't supported: the nokogiri facade is lobzique, which has #{feature}. " \
          "For it, use the nokogiri gem with lobzique's seams (https://github.com/razumau/lobzique#readme)"
      end

      def self.stub_methods(feature, mod, *names)
        names.each do |name|
          # self is the receiver, so a subclass names itself.
          mod.define_singleton_method(name) do |*|
            raise NotImplementedError, Unsupported.message("#{self}.#{name}", feature)
          end
        end
      end

      # With a block, a call for which it returns true gives nil, as in Nokogiri.
      def self.stub_instance_methods(feature, mod, *names, &returns_nil)
        names.each do |name|
          mod.define_method(name) do |*|
            next if returns_nil&.call(self)

            raise NotImplementedError, Unsupported.message("#{self.class}##{name}", feature)
          end
        end
      end

      # const_missing, not placeholder classes: defined? stays false
      # and NameError stays the error.
      def self.stub_constants(feature, mod, *names)
        hook = Module.new do
          define_method(:const_missing) do |name|
            return super(name) unless names.include?(name)

            raise NameError.new(Unsupported.message("#{self}::#{name}", feature), name, receiver: self)
          end
        end
        mod.singleton_class.prepend(hook)
      end

      relax_ng = "no RELAX NG validation"
      stub_methods(relax_ng, XML, :RelaxNG)
      stub_constants(relax_ng, XML, :RelaxNG)

      dtd_declarations = "no nodes for DTD declarations"
      stub_constants(dtd_declarations, XML,
        :AttributeDecl, :ElementDecl, :EntityDecl, :ElementContent, :Notation)
      stub_instance_methods(dtd_declarations, XML::DTD,
        :attributes, :each, :elements, :entities, :keys, :notations)
      stub_instance_methods(dtd_declarations, XML::Document, :create_entity)

      stub_instance_methods("no external DTD subsets", XML::Node, :create_external_subset)

      dtd_validation = "no DTD validation"
      stub_instance_methods(dtd_validation, XML::DTD, :validate)
      stub_instance_methods(dtd_validation, XML::Document, :validate) { |doc| doc.internal_subset.nil? }

      stub_instance_methods("no XInclude", XML::Node, :do_xinclude)

      stub_constants("no SAX parser for HTML", HTML4, :SAX)

      xslt = "no XSLT"
      stub_methods(xslt, Nokogiri, :XSLT)
      stub_constants(xslt, Nokogiri, :XSLT)

      css_tree = "no CSS syntax tree in Ruby (it parses CSS natively)"
      stub_methods(css_tree, CSS, :parse)
      stub_constants(css_tree, CSS, :Tokenizer, :Node)

      slop = "no Slop decorator"
      stub_methods(slop, Nokogiri, :Slop)
      stub_constants(slop, Nokogiri, :Decorators)
      stub_instance_methods(slop, XML::Document, :slop!)

      html4_tables = "no libxml2 HTML4 element and entity tables"
      stub_constants(html4_tables, HTML4, :ElementDescription, :EntityDescription, :EntityLookup, :NamedCharacters)
      stub_instance_methods(html4_tables, XML::Node, :description) { |node| node.document.xml? }
    end
  end
end
