# frozen_string_literal: true

require "minitest/spec"
require "socket"

# The helper.rb of Nokogiri's suites is for its own bundle, so what the suites
# here use of it is defined here.
class Nokogiri::TestCase < Minitest::Spec
  XML_FILE = File.join(FacadeSuite::FIXTURES, "nokogiri/files/staff.xml")
  SNUGGLES_FILE = File.join(FacadeSuite::FIXTURES, "nokogiri/files/snuggles.xml")
  ASSETS_DIR = File.join(FacadeSuite::FIXTURES, "nokogiri/files")
  PO_SCHEMA_FILE = File.join(ASSETS_DIR, "po.xsd")
  PO_XML_FILE = File.join(ASSETS_DIR, "po.xml")

  def refute_valgrind_errors = yield

  def refute_raises = yield

  # Counts the connections made to a local port.
  module MockServer
    def self.supported? = true
  end

  def refute_network_connection(path:, scheme: "http")
    server = TCPServer.new("127.0.0.1", 0)
    yield "#{scheme}://127.0.0.1:#{server.addr[1]}#{path}"
    assert_nil server.accept_nonblock(exception: false).then { _1 unless _1 == :wait_readable }
  ensure
    server&.close
  end
end

Nokogiri::MockServer = Nokogiri::TestCase::MockServer

# The spec-style suites are not in Nokogiri::TestCase.
class Minitest::Test
  def skip_unless_libxml2(*) = nil

  def truffleruby_system_libraries? = false
end

module Nokogiri::SAX
  class TestCase < Nokogiri::TestCase
    # Keeps the arguments of each call.
    class Doc < Nokogiri::XML::SAX::Document
      attr_reader :xmldecls, :start_document_called, :end_document_called, :errors

      def initialize
        @errors = []
        super
      end

      def xmldecl(*args)
        @xmldecls = args.compact
      end

      def start_document
        @start_document_called = true
      end

      def end_document
        @end_document_called = true
      end

      def error(message)
        @errors << message
      end

      # method => [attribute, whether it has one argument]
      {
        warning: [:warnings, true], characters: [:data, true], comment: [:comments, true],
        cdata_block: [:cdata_blocks, true], start_element: [:start_elements, false],
        end_element: [:end_elements, false], start_element_namespace: [:start_elements_namespace, false],
        end_element_namespace: [:end_elements_namespace, false], reference: [:references, false],
        processing_instruction: [:processing_instructions, false]
      }.each do |name, (attribute, single)|
        attr_reader attribute

        define_method(name) do |*args|
          list = instance_variable_get(:"@#{attribute}") || instance_variable_set(:"@#{attribute}", [])
          list << (single ? args.first : args)
          super(*args)
        end
      end
    end

    class DocWithOrderedItems < Nokogiri::XML::SAX::Document
      attr_reader :items

      class Items < Array
        def get_root_content(name)
          first = index { |method, element| method == :start_element && element == name }
          last = rindex { |method, element| method == :end_element_namespace && element == name }
          self.class.new(self[first + 1...last])
        end

        def select_methods(names) = self.class.new(select { |method, *| names.include?(method) })

        def strip_text!(names)
          each { |method, text| text.strip! if names.include?(method) }
        end
      end

      def initialize
        super
        @items = Items.new
      end

      (Nokogiri::XML::SAX::Document.public_instance_methods(false) - [:reference]).each do |name|
        define_method(name) do |*args|
          @items << [name, *args]
          super(*args)
        end
      end
    end
  end
end
$LOAD_PATH.unshift(File.join(FacadeSuite::FIXTURES, "nokogiri"))
$LOADED_FEATURES << File.join(FacadeSuite::FIXTURES, "nokogiri/helper.rb")
