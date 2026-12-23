# frozen_string_literal: true

# Adapted from Nokogiri 1.19.7, lib/nokogiri/xml/builder.rb (MIT, see LICENSE-NOKOGIRI.md).

module Lobzique
  module XML
    # Builds XML and HTML documents: each method call without a receiver
    # of its own adds an element. +xml["prefix"]+ puts the next one
    # in a namespace, +xml.name.classy.thing!+ sets a class and an id,
    # and a trailing underscore (+id_+) avoids the methods of Ruby.
    # +namespace_inheritance: false+ keeps children out of the namespace
    # of their parent.
    class Builder
      include Lobzique::ClassResolver

      DEFAULT_DOCUMENT_OPTIONS = {namespace_inheritance: true}

      # The current Document object being built
      attr_accessor :doc

      # The parent of the current node being built
      attr_accessor :parent

      # A context object for use when the block has no arguments
      attr_accessor :context

      attr_accessor :arity # :nodoc:

      # A builder that adds to the existing node +root+.
      def self.with(root, &block)
        new({}, root, &block)
      end

      # +options+ are attributes to set on the document: +encoding: "UTF-8"+.
      def initialize(options = {}, root = nil, &block)
        if root
          @doc = root.document
          @parent = root
        else
          @parent = @doc = related_class("Document").new
        end

        @context = nil
        @arity = nil
        @ns_prefix = nil

        options = DEFAULT_DOCUMENT_OPTIONS.merge(options)
        options.each do |k, v|
          @doc.send(:"#{k}=", v)
        end

        return unless block

        @arity = block.arity
        if @arity <= 0
          @context = eval("self", block.binding, __FILE__, __LINE__)
          instance_eval(&block)
        else
          yield self
        end

        @parent = @doc
      end

      # Create a Text Node with content of +string+
      def text(string)
        insert(@doc.create_text_node(string))
      end

      # Create a CDATA Node with content of +string+
      def cdata(string)
        insert(doc.create_cdata(string))
      end

      # Create a Comment Node with content of +string+
      def comment(string)
        insert(doc.create_comment(string))
      end

      # Build a tag that is associated with namespace +ns+.  Raises an
      # ArgumentError if +ns+ has not been defined higher in the tree.
      def [](ns_prefix)
        @ns_prefix = ns_prefix.to_s
        self
      end

      # Convert this Builder object to XML
      def to_xml(*args)
        @doc.to_xml(*args)
      end

      # Append the given raw XML +string+ to the document
      def <<(string)
        @doc.fragment(string).children.each { |x| insert(x) }
      end

      def method_missing(method, *args, &block) # :nodoc: # rubocop:disable Style/MissingRespondToMissing
        if @context&.respond_to?(method)
          @context.send(method, *args, &block)
        else
          node = @doc.create_element(method.to_s.sub(/[_!]$/, ""), *args)
          bind_ns(node)
          insert(node, &block)
        end
      end

      private

      def bind_ns(node)
        return if @ns_prefix.nil?

        ancestors = [node, parent, parent.ancestors].flatten
        ancestors.each do |ancestor|
          break if ancestor.nil? || ancestor == @doc

          if (ns = ancestor.namespace_definitions.find { |x| x.prefix == @ns_prefix })
            @ns_prefix = nil
            node.namespace = ns
            break
          end
        end

        return if @ns_prefix.nil?

        raise ArgumentError, "Namespace prefix #{@ns_prefix.inspect} has not been defined"
      end

      # Insert +node+ as a child of the current Node
      def insert(node, &block)
        node = @parent.add_child(node)
        if block
          begin
            old_parent = @parent
            @parent = node
            @arity ||= block.arity
            if @arity <= 0
              instance_eval(&block)
            else
              yield(self)
            end
          ensure
            @parent = old_parent
          end
        end
        NodeBuilder.new(node, self)
      end

      class NodeBuilder # :nodoc:
        def initialize(node, doc_builder)
          @node = node
          @doc_builder = doc_builder
        end

        def []=(k, v)
          @node[k] = v
        end

        def [](k)
          @node[k]
        end

        def method_missing(method, *args, &block) # rubocop:disable Style/MissingRespondToMissing
          opts = args.last.is_a?(Hash) ? args.pop : {}
          case method.to_s
          when /^(.*)!$/
            @node["id"] = Regexp.last_match(1)
            @node.content = args.first if args.first
          when /^(.*)=/
            @node[Regexp.last_match(1)] = args.first
          else
            @node["class"] =
              ((@node["class"] || "").split(/\s/) + [method.to_s]).join(" ")
            @node.content = args.first if args.first
          end

          # Assign any extra options
          opts.each do |k, v|
            @node[k.to_s] = ((@node[k.to_s] || "").split(/\s/) + [v]).join(" ")
          end

          if block
            old_parent = @doc_builder.parent
            @doc_builder.parent = @node

            arity = @doc_builder.arity || block.arity
            value = if arity <= 0
              @doc_builder.instance_eval(&block)
            else
              yield(@doc_builder)
            end

            @doc_builder.parent = old_parent
            return value
          end
          self
        end
      end
    end
  end
end
