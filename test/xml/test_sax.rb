# frozen_string_literal: true

require "test_helper"
require "nokogiri"
require "stringio"
require "tempfile"

# XML::SAX, where test/fixtures/nokogiri/xml/sax doesn't look: those suites run
# in test/facade. The same tests run against Nokogiri.
module XMLSAXContract
  # Keeps the calls. Adjacent text is joined, since both can split it.
  module Log
    CALLS = %i[xmldecl start_document end_document start_element_namespace end_element_namespace
      characters reference comment cdata_block processing_instruction error].freeze

    def log = @log ||= []

    CALLS.each do |name|
      define_method(name) do |*args|
        if name == :characters && log.last&.first == name
          log.last[1] += args.first
        else
          args = [:message] if name == :error
          log << [name, *args.map { |arg| arg.is_a?(Array) ? arg.map(&:to_a) : arg }]
        end
        super(*args) unless name == :error
      end
    end
  end

  XML = <<~XML
    <?xml version="1.0" encoding="UTF-8" standalone="yes"?>
    <!DOCTYPE feed [<!ENTITY e "x<b/>y"><!ATTLIST feed kind CDATA "z">]>
    <!-- c -->
    <feed xmlns="urn:feed" xmlns:m="urn:media" m:kind="é">
      <m:thumb url=""/>a &lt; &e;<![CDATA[<c>]]><?e f?><?g?></feed>
  XML

  EVENTS = [
    [:xmldecl, "1.0", "UTF-8", "yes"],
    [:start_document],
    [:comment, " c "],
    [:start_element_namespace, "feed", [["kind", "m", "urn:media", "é"], ["kind", nil, nil, "z"]],
      nil, "urn:feed", [[nil, "urn:feed"], ["m", "urn:media"]]],
    [:characters, "\n  "],
    [:start_element_namespace, "thumb", [["url", nil, nil, ""]], "m", "urn:media", []],
    [:end_element_namespace, "thumb", "m", "urn:media"],
    [:characters, "a < x"],
    [:start_element_namespace, "b", [], nil, "urn:feed", []],
    [:end_element_namespace, "b", nil, "urn:feed"],
    [:characters, "y"],
    [:cdata_block, "<c>"],
    [:processing_instruction, "e", "f"],
    [:processing_instruction, "g", nil],
    [:end_element_namespace, "feed", nil, "urn:feed"],
    [:end_document]
  ].freeze

  def test_every_event
    assert_equal EVENTS, events(XML, &:replace!)
  end

  def test_references_follow_the_content
    y = EVENTS.index([:characters, "y"])
    assert_equal EVENTS.dup.insert(y + 1, [:reference, "e", "x<b/>y"]), events(XML)
  end

  def test_an_io_is_read_as_a_string_is
    assert_equal EVENTS, events(StringIO.new(XML), &:replace!)
  end

  def test_a_file
    Tempfile.create do |file|
      file.write(XML)
      file.close
      handler = new_handler
      root::XML::SAX::Parser.new(handler).parse_file(file.path) { _1.replace_entities = true }
      assert_equal EVENTS, handler.log
    end
  end

  def test_pieces_of_every_size
    [1, 2, 3, 7, 100].each do |size|
      handler = new_handler
      parser = root::XML::SAX::PushParser.new(handler)
      parser.replace_entities = true
      XML.b.scan(/.{1,#{size}}/mn) { parser << _1 }
      refute_equal [:end_document], handler.log.last
      parser.finish
      assert_equal EVENTS, handler.log
    end
  end

  def test_encodings
    latin = "<?xml version='1.0' encoding='ISO-8859-1'?><a>\xE9</a>".b
    japanese = "<?xml version='1.0' encoding='Shift_JIS'?><a>日本</a>".encode("Shift_JIS").b
    utf16 = "\uFEFF<a>é😀</a>".encode("UTF-16LE").b
    [[latin, "é"], [japanese, "日本"], [utf16, "é😀"]].each do |xml, text|
      assert_includes events(xml), [:characters, text]
      handler = new_handler
      parser = root::XML::SAX::PushParser.new(handler)
      xml.each_char { parser << _1 }
      parser.finish
      assert_includes handler.log, [:characters, text]
    end
  end

  # multi_xml decodes attributes for this.
  def test_ampersands_in_attributes_are_references
    xml = "<a xmlns:p='u&amp;v' b='&amp;lt;&#38;&lt;'/>"
    event = [:start_element_namespace, "a", [["b", nil, nil, "&#38;lt;&#38;<"]], nil, nil, [["p", "u&v"]]]
    assert_equal event, events(xml)[1]
    assert_equal ["&lt;&<"], events(xml, &:replace!)[1][2].map(&:last)
  end

  def test_elements_with_a_namespace_that_is_not_defined
    assert_equal [
      [:start_document], [:message], [:message],
      [:start_element_namespace, "a", [["b", "q", nil, "1"]], "p", nil, []],
      [:end_element_namespace, "a", "p", nil], [:end_document]
    ].map { (_1 == [:message]) ? [:error, :message] : _1 }, events("<p:a q:b='1'/>")
  end

  def test_the_document_ends_after_an_error
    assert_equal [
      [:start_document], [:start_element_namespace, "a", [], nil, nil, []], [:characters, "x"],
      [:error, :message], [:end_document]
    ], events("<a>x</b>")
  end

  def test_an_exception_in_a_handler_ends_the_parse
    handler = new_handler
    handler.define_singleton_method(:end_element) { |_| raise IOError, "stop" }
    error = assert_raises(IOError) { root::XML::SAX::Parser.new(handler).parse("<a><b/><c/></a>") }
    assert_equal "stop", error.message
    assert_equal [:end_element_namespace, "b", nil, nil], handler.log.last
  end

  # simple_xlsx_reader needs it.
  def test_the_input_ends_where_the_io_raises
    [IOError, Interrupt].each do |error|
      pieces = ["<a>x", error]
      io = Object.new
      io.define_singleton_method(:close) {}
      io.define_singleton_method(:read) { |_| pieces.shift.then { (_1 == error) ? raise(error) : _1 } }
      handler = new_handler
      warnings = []
      handler.define_singleton_method(:warning) { warnings << _1 }
      parsing = -> { root::XML::SAX::Parser.new(handler).parse(io) }
      next assert_raises(Interrupt, &parsing) if error == Interrupt

      parsing.call
      assert_equal [[:characters, "x"], [:error, :message], [:end_document]], handler.log.last(3)
      assert_equal 1, warnings.size
    end
  end

  def test_the_document_can_be_replaced
    first, second = new_handler, new_handler
    parser = root::XML::SAX::Parser.new(first)
    first.define_singleton_method(:start_element) { |*| parser.document = second }
    parser.parse("<a>x</a>")
    assert_equal [:characters, :end_element_namespace, :end_document], second.log.map(&:first)
  end

  def test_a_failed_push_parser_raises_at_each_write
    parser = root::XML::SAX::PushParser.new(new_handler, "file.xml")
    errors = ["<a></b>", "<c>", nil].map { |xml| assert_raises(root::XML::SyntaxError) { parser << xml } }
    assert_equal 1, errors.map(&:message).uniq.size
    assert_equal [3], errors.map(&:level).uniq
    assert_equal 1, errors.first.line
  end

  def test_nothing_is_read_after_the_last_piece
    handler = new_handler
    parser = root::XML::SAX::PushParser.new(handler)
    parser.write("<a/>", true)
    parser << "<b/>"
    parser.finish
    assert_equal 1, handler.log.count([:end_document])
    refute_includes handler.log.flatten, "b"
  end

  def test_allocation
    assert_raises(TypeError) { root::XML::SAX::ParserContext.allocate }
    assert_raises(TypeError) { root::XML::SAX::ParserContext.new("<a/>").dup }
    assert_raises(TypeError) { root::XML::SAX::ParserContext.native_memory("<a/>", "UTF-8") }
    assert_raises(RuntimeError) { root::XML::SAX::ParserContext.file("/no/such/file") }
  end

  def new_handler = Class.new(root::XML::SAX::Document) { prepend Log }.new

  def events(source)
    handler = new_handler
    root::XML::SAX::Parser.new(handler).parse(source) do |context|
      context.define_singleton_method(:replace!) { self.replace_entities = true }
      yield context if block_given?
    end
    handler.log
  end
end

class TestXMLSAXNokogiri < Minitest::Test
  include XMLSAXContract

  def root = Nokogiri
end

class TestXMLSAXLobzique < Minitest::Test
  include XMLSAXContract

  def root = Lobzique

  # Departures (docs/departures.md): libxml2 goes on after the error with recovery,
  # and leaves entities in attributes as references without replace_entities.
  def test_a_fatal_error_ends_the_parse_with_recovery
    log = events("<a><b></a><c/>") { _1.recovery = true }
    assert_equal [[:error, :message], [:end_document]], log.last(2)
  end

  def test_entities_in_attributes_are_expanded
    xml = "<!DOCTYPE a [<!ENTITY e 'x&#38;amp;y'>]><a b='&e;'/>"
    assert_equal ["x&#38;y"], events(xml)[1][2].map(&:last)
    assert_equal ["x&y"], events(xml, &:replace!)[1][2].map(&:last)
  end

  def test_a_context_can_be_parsed_again
    context = root::XML::SAX::ParserContext.new("<a>x</a>")
    logs = Array.new(2) do
      handler = new_handler
      context.parse_with(root::XML::SAX::Parser.new(handler))
      handler.log
    end
    assert_equal 1, logs.uniq.size
  end

  def test_an_io_is_not_read_ahead
    reads = 0
    io = StringIO.new("<a>#{"<b/>" * 10_000}</a>")
    io.define_singleton_method(:read) { |size| super(size).tap { reads += 1 } }
    handler = new_handler
    handler.define_singleton_method(:start_element) { |*| throw :first, reads }
    assert_equal(1, catch(:first) { root::XML::SAX::Parser.new(handler).parse(io) })
  end

  def test_an_uninitialized_push_parser
    parser = root::XML::SAX::PushParser.allocate
    calls = {write: ["<a/>"], finish: [], options: [], "options=": [0], replace_entities: [], "replace_entities=": [true]}
    calls.each do |method, arguments|
      error = assert_raises(RuntimeError) { parser.public_send(method, *arguments) }
      assert_equal "Uninitialized #{root}::XML::SAX::PushParser struct (null data pointer)", error.message
    end
  end

  # Each write to the parser from a handler comes after what was written before.
  def test_a_handler_can_write
    handler = new_handler
    parser = root::XML::SAX::PushParser.new(handler)
    handler.define_singleton_method(:comment) { |_| parser << "<c/></a>" }
    parser << "<a><!-- --><b/>"
    parser.finish
    names = handler.log.select { _1.first == :start_element_namespace }.map { _1[1] }
    assert_equal %w[a b c], names
  end

  def test_an_interrupt_during_a_parse
    assert_interruptible { |xml| root::XML::SAX::Parser.new.parse(xml) }
  end

  def test_an_interrupt_during_a_write
    assert_interruptible { |xml| root::XML::SAX::PushParser.new.write(xml) }
  end

  private def assert_interruptible
    xml = "<a>#{"<b>x</b>" * 200_000}</a>"
    parsing = Thread.new {
      Thread.stop
      yield xml
    }
    parsing.report_on_exception = false
    Thread.pass until parsing.stop?
    parsing.raise(Interrupt)
    assert_raises(Interrupt) { parsing.join }
  end
end
