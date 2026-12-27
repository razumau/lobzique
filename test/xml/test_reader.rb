# frozen_string_literal: true

require "test_helper"
require "nokogiri"
require "stringio"

# XML::Reader, where test/fixtures/nokogiri/xml/test_reader.rb doesn't look:
# that suite runs in test/facade. The same tests run against Nokogiri.
module XMLReaderContract
  XML = <<~XML
    <?xml version="1.0"?>
    <!DOCTYPE feed>
    <feed xmlns="urn:feed" xmlns:m="urn:media" m:kind="x" kind="y" xml:lang="en">
      <m:thumb url=""/><entry></entry>a &amp; b<![CDATA[<c>]]><!-- d --><?e f?><?g?></feed>
  XML

  def test_every_kind_of_node
    assert_equal [
      [10, "feed", nil, 0],
      [1, "feed", nil, 0],
      [14, "#text", "\n  ", 1],
      [1, "m:thumb", nil, 1],
      [1, "entry", nil, 1],
      [15, "entry", nil, 1],
      [3, "#text", "a & b", 1],
      [4, "#cdata-section", "<c>", 1],
      [8, "#comment", " d ", 1],
      [7, "e", "f", 1],
      [7, "g", nil, 1],
      [15, "feed", nil, 0]
    ], reader(XML).map { [_1.node_type, _1.name, _1.value, _1.depth] }
  end

  def test_entities_that_are_not_loaded
    nodes = reader("<!DOCTYPE a SYSTEM 'x'><a b='1&e;2'>3&e;4</a>").map { [_1.node_type, _1.name, _1.value, _1.value?, _1.outer_xml] }
    assert_equal [1, "a", nil, false, %(<a b="12">3&e;4</a>)], nodes[1]
    assert_equal [[3, "#text", "3", true, "3"], [5, "e", nil, false, "&e;"], [3, "#text", "4", true, "4"]], nodes[2..4]
  end

  def test_attributes_by_name
    feed = at("feed")
    assert_equal "y", feed.attribute("kind")
    assert_equal "x", feed.attribute("m:kind")
    assert_equal "en", feed.attribute("xml:lang")
    assert_equal "urn:feed", feed.attribute("xmlns")
    assert_equal "urn:media", feed.attribute("xmlns:m")
    assert_nil feed.attribute("lang")
    assert_nil feed.attribute("n:kind")
    assert_nil feed.attribute("xmlns:n")
    assert_raises(TypeError) { feed.attribute(1) }
  end

  # The hash has local names, so of the two only the last is in it.
  def test_attributes_as_hashes
    feed = at("feed")
    assert_equal({"kind" => "y", "lang" => "en"}, feed.attribute_hash)
    assert_equal({"xmlns" => "urn:feed", "xmlns:m" => "urn:media"}, feed.namespaces)
    assert_equal ["urn:feed", "urn:media", "x", "y", "en", nil], (0..5).map { feed.attribute_at(_1) }
    assert_equal "urn:feed", feed.attribute_at(-1)
    assert_equal 5, feed.attribute_count
  end

  def test_an_attribute_with_a_prefix_from_an_ancestor
    child = at("b", "<a xmlns:p='u'><b p:c='1'/></a>")
    assert_equal "1", child.attribute("p:c")
  end

  def test_an_end_tag_has_the_attributes_of_its_start_tag
    last = nil
    reader("<a b='1'>x</a>").each { last = [_1.node_type, _1.attributes, _1.attribute("b"), _1.attributes?, _1.attribute_count] }
    assert_equal [15, {"b" => "1"}, "1", true, 0], last
  end

  def test_markup_defines_the_namespaces_it_uses
    entry = at("entry", "<feed xmlns='u' xmlns:p='v' xmlns:q='w'><entry><p:a/>é<b/></entry></feed>")
    assert_equal %(<entry xmlns="u" xmlns:p="v"><p:a/>é<b/></entry>), entry.outer_xml
    assert_equal %(<p:a xmlns:p="v"/>é<b xmlns="u"/>), entry.inner_xml
  end

  # Markup read ahead is still read.
  def test_reading_on_after_markup
    names = []
    reader("<a><b><c/>x</b><d/></a>").each do |node|
      node.outer_xml
      node.inner_xml
      names << node.name
    end
    assert_equal %w[a b c #text b d a], names
  end

  # As creek does for the text of a cell
  def test_read_inside_each
    values = []
    reader("<r><v>1</v><v>2</v></r>").each do |node|
      next unless node.name == "v" && node.node_type == root::XML::Reader::TYPE_ELEMENT

      node.read
      values << node.value
    end
    assert_equal %w[1 2], values
  end

  # As roo calls it
  def test_no_blanks
    source = "<a> <b> </b> <c>x</c> </a>"
    nodes = root::XML::Reader(source, nil, nil, root::XML::ParseOptions::NOBLANKS)
    assert_equal ["a", "b", "#text", "b", "c", "#text", "c", "a"], nodes.map(&:name)
  end

  def test_the_block_changes_the_options
    nodes = root::XML::Reader.new("<a> <b/> </a>") { |options| options.noblanks }
    assert_equal %w[a b a], nodes.map(&:name)
  end

  def test_encodings
    latin = "<?xml version='1.0' encoding='ISO-8859-1'?><a>\xE9</a>".b
    assert_equal [["ISO-8859-1"], ["é"]], encodings_and_values(reader(latin))
    assert_equal [["ISO-8859-1"], ["é"]], encodings_and_values(root::XML::Reader.from_memory("<a>\xE9</a>".b, nil, "ISO-8859-1"))
    assert_equal [["UTF-8"], ["é"]], encodings_and_values(reader("<a>é</a>"))
    assert_equal [["ISO-8859-1"], ["é"]], encodings_and_values(root::XML::Reader.from_io(StringIO.new(latin)))
  end

  def test_the_url_is_the_base
    source = "<a><b xml:base='c/d'/></a>"
    uris = root::XML::Reader.from_memory(source, "http://example.com/x/y").map(&:base_uri)
    assert_equal ["http://example.com/x/y", "http://example.com/x/c/d", "http://example.com/x/y"], uris
  end

  def test_after_the_end
    nodes = reader("<a/>")
    nodes.each {}
    assert_nil nodes.read
    assert_nil nodes.name
    assert_nil nodes.outer_xml
    assert_equal 0, nodes.node_type
  end

  def test_a_syntax_error_is_raised_with_any_options
    recover = root::XML::ParseOptions::RECOVER
    [0, recover].each do |options|
      nodes = root::XML::Reader.from_memory("<a><b></a>", nil, nil, options)
      assert_raises(root::XML::SyntaxError) { nodes.each {} }
      refute_empty nodes.errors
      assert_raises(root::XML::SyntaxError) { nodes.read }
    end
  end

  def test_namespace_errors_do_not_end_the_document
    nodes = reader("<p:a/>")
    assert_equal ["p:a"], nodes.map(&:name)
    assert_equal 1, nodes.errors.size
    refute_predicate nodes.errors.first, :fatal?
  end

  def test_construction
    assert_raises(ArgumentError) { root::XML::Reader.from_memory }
    assert_raises(TypeError) { root::XML::Reader.from_memory(1) }
    assert_raises(TypeError) { reader("<a/>").dup }
  end

  def reader(source) = root::XML::Reader.new(source)

  def at(name, source = XML)
    nodes = reader(source)
    nodes.read until nodes.name == name && nodes.node_type == 1
    nodes
  end

  def encodings_and_values(nodes)
    nodes.map { [_1.encoding, _1.value] }.transpose.map { |values| values.compact.uniq }
  end
end

class TestXMLReaderNokogiri < Minitest::Test
  include XMLReaderContract

  def root = Nokogiri
end

class TestXMLReaderLobzique < Minitest::Test
  include XMLReaderContract

  def root = Lobzique

  # A departure: libxml2 parses ahead, so it raises before these nodes.
  def test_what_precedes_an_error_is_read
    names = []
    nodes = reader("<a><b/>text</c>")
    assert_raises(Lobzique::XML::SyntaxError) { nodes.each { names << _1.name } }
    assert_equal ["a", "b", "#text"], names
    assert_equal root::XML::Reader::TYPE_NONE, nodes.node_type
  end

  def test_the_state
    nodes = reader("<a/>")
    assert_equal 0, nodes.state
    nodes.read
    assert_equal 1, nodes.state
    nodes.read
    assert_equal 3, nodes.state
    nodes = reader("<a")
    assert_raises(Lobzique::XML::SyntaxError) { nodes.read }
    assert_equal 2, nodes.state
  end

  def test_an_io_is_read_as_the_cursor_moves
    reads = 0
    io = StringIO.new("<a>#{"<b/>" * 10_000}</a>")
    io.define_singleton_method(:read) { |size| super(size).tap { reads += 1 } }
    nodes = root::XML::Reader.from_io(io)
    assert_equal 0, reads
    nodes.read
    assert_equal 1, reads
    assert_equal 40_007, nodes.outer_xml.bytesize
    assert_equal 10_001, nodes.count
  end

  def test_reading_goes_on_after_an_error_of_the_io
    pieces = ["<a><b", IOError, "/>x", IOError, "</a>", nil]
    io = Object.new
    io.define_singleton_method(:read) { |_| pieces.shift.then { (_1 == IOError) ? raise(IOError) : _1 } }
    nodes = root::XML::Reader.from_io(io)
    assert_equal "a", nodes.read.name
    assert_raises(IOError) { nodes.read }
    assert_equal "b", nodes.read.name
    assert_raises(IOError) { nodes.read }
    assert_equal "x", nodes.read.value
    assert_equal "a", nodes.read.name
    assert_nil nodes.read
  end

  def test_markup_after_an_error_of_the_io
    pieces = ["<a>x<b/>", IOError, "y</a>"]
    reads = 0
    io = Object.new
    io.define_singleton_method(:read) do |_|
      raise "reads forever" if (reads += 1) > 10
      piece = pieces.shift
      (piece == IOError) ? raise(IOError) : piece
    end
    nodes = root::XML::Reader.from_io(io)
    assert_raises(IOError) { nodes.each {} }
    assert_nil nodes.outer_xml
    assert_nil nodes.inner_xml
    assert_equal ["y", nil], [nodes.read.value, nodes.read.value]
  end

  def test_an_interrupt_while_looking_ahead
    nodes = reader("<a>#{"<b>x</b>" * 200_000}</a>")
    nodes.read
    waiting = Thread.new {
      Thread.stop
      nodes.outer_xml
    }
    waiting.report_on_exception = false
    Thread.pass until waiting.stop?
    waiting.raise(Interrupt)
    assert_raises(Interrupt) { waiting.join }
    assert_equal 1_600_007, nodes.outer_xml.bytesize
    nodes.read
    assert_equal "b", nodes.name
  end
end
