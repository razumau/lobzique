# frozen_string_literal: true

require "test_helper"
require "nokogiri"
require "stringio"
require "tempfile"

# XML::Document.parse and what is built on it, on well-formed input and in how
# errors are reported (docs/xml.md). The same tests run against Nokogiri.
module XMLParseContract
  XML = <<~XML
    <?xml version="1.0" encoding="UTF-8" standalone="yes"?>
    <?style a="b"?>
    <!DOCTYPE feed SYSTEM "feed.dtd">
    <feed xmlns="urn:feed" xmlns:m="urn:media" m:kind="x">
      <entry id="1">café &amp; <![CDATA[<b>]]></entry>
      <m:thumb xml:lang="en"/>
      <!-- note -->
    </feed>
  XML

  def test_entry_points
    [root.XML("<a/>"), root::XML.parse("<a/>"), root::XML::Document.parse("<a/>")].each do |doc|
      assert_instance_of root::XML::Document, doc
      assert_predicate doc, :xml?
      assert_equal "a", doc.root.name
      assert_empty doc.errors
    end
  end

  def test_document_properties
    doc = root.XML(XML, "http://example.com/feed")
    assert_equal ["1.0", "UTF-8", "http://example.com/feed"], [doc.version, doc.encoding, doc.url]
    assert_equal ["feed", nil, "feed.dtd"], [doc.internal_subset.name, doc.internal_subset.external_id, doc.internal_subset.system_id]
    assert_equal XML, doc.to_xml
    assert_equal XML, doc.dup.to_xml
  end

  def test_node_classes
    doc = root.XML(XML)
    instruction, doctype, feed = doc.children.to_a
    assert_instance_of root::XML::ProcessingInstruction, instruction
    assert_equal ["style", 'a="b"'], [instruction.name, instruction.content]
    assert_predicate instruction, :processing_instruction?
    assert_instance_of root::XML::DTD, doctype
    assert_equal [root::XML::Text, root::XML::CDATA], feed.element_children[0].children.map(&:class)
    assert_equal "café & <b>", feed.element_children[0].text
    assert_equal " note ", doc.at_xpath("//comment()").content
  end

  def test_new_processing_instruction
    doc = root.XML("<a/>")
    instruction = root::XML::ProcessingInstruction.new(doc, "p", "q")
    doc.root << instruction
    assert_equal "<a><?p q?></a>", doc.root.to_xml(save_with: 0)
  end

  def test_namespaces
    feed = root.XML(XML).root
    assert_equal({"xmlns" => "urn:feed", "xmlns:m" => "urn:media"}, feed.namespaces)
    assert_equal [nil, "urn:feed"], [feed.namespace.prefix, feed.namespace.href]
    thumb = feed.element_children[1]
    assert_equal ["thumb", "m", "urn:media"], [thumb.name, thumb.namespace.prefix, thumb.namespace.href]
    assert_equal "en", thumb["xml:lang"]
    assert_equal "x", feed["m:kind"]
    assert_equal "x", feed.attribute_with_ns("kind", "urn:media").value
    assert_equal "/*/m:thumb", thumb.path
  end

  def test_html_namespaces_keep_their_own_prefixes
    doc = root.XML(%(<s:svg xmlns:s="http://www.w3.org/2000/svg" xmlns:q="http://www.w3.org/1999/xlink" q:href="1"/>))
    assert_equal ["s", "q"], [doc.root.namespace.prefix, doc.root.attribute_nodes[0].namespace.prefix]
    doc = root.XML(%(<html xmlns="http://www.w3.org/1999/xhtml"><br/></html>))
    assert_equal "http://www.w3.org/1999/xhtml", doc.at_css("br").namespace.href
    assert_empty doc.xpath("//br")
  end

  def test_searching
    doc = root.XML(XML)
    assert_equal "1", doc.at_css("entry")["id"]
    assert_empty doc.css("ENTRY")
    assert_empty doc.xpath("//entry")
    assert_equal 1, doc.xpath("//xmlns:entry").size
    assert_equal 1, doc.xpath("//m:thumb").size
    assert_equal 1, doc.css("m|thumb").size
    assert_equal 1, doc.xpath("//x:thumb", "x" => "urn:media").size
  end

  LINES = <<~XML
    <?xml version="1.0"?>
    <!DOCTYPE a [
      <!ENTITY e "x">
    ]>
    <!-- 1
         2 -->
    <a
      b="1"
      c="2">text
    text<d
    /><?p 1
    2?><![CDATA[3]]>
      <e/>&e;&amp;
    text</a>
  XML

  def test_lines
    doc = root.XML(LINES)
    comment, a = doc.children.to_a.last(2)
    assert_equal [6, 9], [comment.line, a.line]
    assert_equal [9, 9], a.attribute_nodes.map(&:line)
    assert_equal [10, 11, 12, 12, 13, 13], a.children.first(6).map(&:line)
    assert_equal 14, a.children.last.line
    assert_equal [9, 13], [doc.dup.root.line, doc.at("e").dup.line]
    [doc, doc.internal_subset].each { |node| refute_respond_to node, :line }
  end

  def test_lines_of_nodes_that_move_or_are_new
    doc = root.XML(LINES)
    node = root::XML::Node.new("n", doc)
    assert_equal 0, node.line
    node.line = 7
    assert_equal [7, 7], [node.line, node.dup.line]
    other = root.XML("<z/>")
    other.root << doc.at("e")
    assert_equal 13, other.at("e").line
    assert_equal [1, 2], doc.root.parse("<k/>\n<l/>").select(&:element?).map(&:line)
  end

  def test_lines_past_16_bits
    assert_equal 70_001, root.XML("<r>#{"\n" * 70_000}<a/>t</r>").at("a").line
  end

  def test_lines_with_noblanks
    doc = root.XML("<r>\n <a>\n </a>\n\n <b/>\n</r>", &:noblanks)
    assert_equal [2, 5], doc.root.element_children.map(&:line)
    assert_equal 3, doc.at("a").child.line
  end

  def test_collect_namespaces
    assert_equal({"xmlns" => "urn:feed", "xmlns:m" => "urn:media"}, root.XML(XML).collect_namespaces)
    {
      "<a/>" => {},
      "<a xmlns:p='1' xml:lang='en'><q:b xmlns:q='2' xmlns='3'/></a>" => {"xmlns:p" => "1", "xmlns:q" => "2", "xmlns" => "3"},
      "<a xmlns:p='1'><b xmlns:p='2'/></a>" => {"xmlns:p" => "2"},
      "<a xmlns:p='1'><b xmlns:p='2'/><c/></a>" => {"xmlns:p" => "1"},
      "<a xmlns='1'><b xmlns=''/></a>" => {"xmlns" => ""}
    }.each { |input, expected| assert_equal expected, root.XML(input).collect_namespaces, input }
    assert_empty root::XML::Document.new.collect_namespaces
  end

  def test_remove_namespaces
    doc = root.XML(XML)
    assert_same doc, doc.remove_namespaces!
    assert_equal 1, doc.xpath("//entry").size
    assert_equal %(<feed kind="x">), doc.root.to_xml.lines.first.chomp
    assert_nil doc.root.namespace
  end

  def test_io
    assert_equal "a", root.XML(StringIO.new("<a/>")).root.name
    Tempfile.create(["doc", ".xml"]) do |file|
      file.write("<a/>")
      file.flush
      File.open(file.path) { assert_equal [file.path, "a"], root.XML(_1).then { |doc| [doc.url, doc.root.name] } }
      assert_equal file.path, root.XML(Pathname(file.path)).url
    end
  end

  def test_empty_input
    [nil, "", StringIO.new("")].each do |input|
      assert_nil root.XML(input).root
      error = assert_raises(root::XML::SyntaxError) { root.XML(input, &:strict) }
      assert_equal "Empty document", error.message
    end
    assert_equal "UTF-8", root.XML("", nil, "UTF-8").encoding
  end

  def test_encodings
    text = "<a>é</a>"
    [
      [text, nil, nil],
      ["\uFEFF#{text}", nil, nil],
      ["\uFEFF#{text}".encode("UTF-16LE"), nil, nil],
      [%(<?xml version="1.0" encoding="iso-8859-1"?>#{text}).encode("ISO-8859-1"), nil, "iso-8859-1"],
      [%(\uFEFF<?xml version="1.0" encoding="UTF-16"?>#{text}).encode("UTF-16BE"), nil, "UTF-16"],
      [%(<?xml version="1.0" encoding="Shift_JIS"?><a>\u3042</a>).encode("Shift_JIS"), nil, "Shift_JIS"],
      [text.encode("ISO-8859-1"), "ISO-8859-1", "ISO-8859-1"],
      [%(<?xml version="1.0" encoding="ISO-8859-1"?>#{text}), "UTF-8", "UTF-8"]
    ].each do |input, given, encoding|
      doc = root.XML(input, nil, given)
      assert_empty doc.errors
      assert_equal input.include?("Shift_JIS".encode(input.encoding)) ? "\u3042" : "é", doc.root.text
      encoding ? assert_equal(encoding, doc.encoding) : assert_nil(doc.encoding)
    end
  end

  def test_unsupported_encodings
    doc = root.XML("<a/>", nil, "nope")
    assert_equal "a", doc.root.name
    assert_equal ["Unsupported encoding: nope", 32, true], doc.errors[0].then { [_1.to_s[/Unsup.*/], _1.code, _1.warning?] }
    ["é", "\xE9".b].zip(["é", "\uFFFD"]).each do |input, text|
      doc = root.XML(%(<?xml version="1.0" encoding="nope"?><a>).b + input.b + "<b/></a>")
      assert_equal [text, nil], [doc.text, doc.encoding]
      assert_equal %(<?xml version="1.0"?>\n<a>#{text}<b/></a>\n), doc.to_xml(encoding: "UTF-8").sub(' encoding="UTF-8"', "")
      assert_equal [32, true], doc.errors[0].then { [_1.code, _1.fatal?] }
    end
    assert_raises(root::XML::SyntaxError) { root.XML(%(<?xml version="1.0" encoding="nope"?><a/>), &:strict) }
    assert_nil root.XML(%(<?xml version="1.0" encoding="UTF-16"?><a/>)).root
  end

  def test_recovery_and_strictness
    doc = root.XML("<a>x<b>y")
    assert_equal "<a>x<b>y</b></a>", doc.root.to_xml
    error = doc.errors.fetch(0)
    assert_instance_of root::XML::SyntaxError, error
    assert_predicate error, :fatal?
    assert_equal [1, 1, 77], [error.line, error.domain, error.code]
    assert_raises(root::XML::SyntaxError) { root.XML("<a>x<b>y", &:strict) }
    assert_raises(root::XML::SyntaxError) { root.XML("<a>x<b>y", nil, nil, root::XML::ParseOptions::STRICT) }
    assert_empty root.XML("<a/>", &:strict).errors
  end

  # The tree of each is libxml2's.
  RECOVERED = {
    "<a>1 & 2<b/></a>" => "<a>1  2<b/></a>",
    "<a>?x=1&y=2<b/></a>" => "<a>?x=1=2<b/></a>",
    %(<a b="?x=1&y=2 & 3"/>) => %(<a b="?x=1=2  3"/>),
    "<a>1&#0;2&#x;3&#;4&#5</a>" => "<a>1234</a>",
    "<a>1 < 2 <3 <!x> <? y ?><b/></a>" => "<a>1  2 3 !x&gt;  y ?&gt;<b/></a>",
    "<a><b><c>1</b>2</a>" => "<a><b><c>1</c>2</b></a>",
    "<a><b>1<br>2</b><c/></a>" => "<a><b>1<br>2</br><c/></b></a>",
    "<a><b>1</></a>" => "<a><b>1</b></a>",
    "<a><b>1</b x><c/></a>" => "<a><b>1</b>x&gt;<c/></a>",
    "<a>1\x01<b/>\x02\u{FFFE}</a>" => "<a>1<b/></a>",
    "<a b='1\xFF'>2\xE9 3<b/></a>" => "<a b=\"1&#xFFFD;\">2\uFFFD 3<b/></a>",
    "<a xmlns='u' xmlns='v'><b/></a>" => %(<a xmlns="u"><b/></a>),
    "<a><b c=1 d='2'/><e/></a>" => %(<a><b/>1 d='2'/&gt;<e/></a>),
    "<a><b c>1</b><b c d/><e/></a>" => %(<a><b>1</b><b/>d/&gt;<e/></a>),
    "<a><b c='1'd='2'/><e/></a>" => %(<a><b c="1"/>d='2'/&gt;<e/></a>),
    "<a><b <c/></a>" => "<a><b/><c/></a>",
    "<a b=1><c/></a>" => "<a/>",
    "<a b='<c>'/>" => %(<a b="&lt;c&gt;"/>),
    "\n<?xml version='1.0'?>\n<a/>" => "<?xml version='1.0'?><a/>",
    "<a><?xml version='1.0'?><b/></a>" => "<a><?xml version='1.0'?><b/></a>",
    "<?xml version='2.0'?><a/>" => "<a/>",
    "<?xml encoding='UTF-8'?><a/>" => "<a/>",
    "<?xml version=1.0?><a/>" => "<a/>",
    "<?xml version='1.0' standalone='maybe'?><a/>" => "<a/>",
    "<?xml version='1.0'><a/>" => "<a/>",
    "<a><!-- 1 -- 2 --><b/></a>" => "<a><!-- 1 -- 2 --><b/></a>",
    "<a/><b/>" => "<a/>",
    "<a><b>1" => "<a><b>1</b></a>",
    "1<a/>" => ""
  }.freeze

  def test_malformed_markup_is_recovered_from
    RECOVERED.each do |input, expected|
      doc = root.XML(input)
      assert_equal expected, doc.children.map { _1.to_xml(save_with: 0, encoding: "UTF-8") }.join, input
      assert doc.errors.any?(&:fatal?), input
      assert_raises(root::XML::SyntaxError, input) { root.XML(input, &:strict) }
    end
  end

  def test_one_error_in_a_feed_loses_nothing
    items = (1..10).map { "<item><title>#{(_1 == 3) ? "a & b" : _1}</title></item>" }
    doc = root.XML("<?xml version='1.0'?><rss><channel>#{items.join("\n")}</channel></rss>")
    assert_equal 10, doc.css("item").size
    assert_equal [3, 3, 68], doc.errors.fetch(0).then { [_1.line, _1.level, _1.code] }
  end

  def test_fragments_are_recovered_from
    assert_equal "<a>1  2</a><b/>", root::XML.fragment("<a>1 & 2</a><b/>").to_xml(save_with: 0)
    doc = root.XML("<r/>")
    assert_equal %w[a b], doc.root.parse("<a>1 & \xFF</a><b/>").map(&:name)
    assert_predicate doc.errors.first, :fatal?
  end

  def test_undefined_prefixes_are_not_fatal
    doc = root.XML(%(<a><x:b y:c="1"/></a>), &:strict)
    assert_equal ["x:b", nil], doc.root.child.then { [_1.name, _1.namespace] }
    assert_equal "1", doc.root.child["y:c"]
    assert_equal [201, 201], doc.errors.map(&:code)
    assert doc.errors.all?(&:error?)
  end

  def test_noblanks
    doc = root.XML("<a>\n  <b> </b>\n  <c>t</c>\n</a>", &:noblanks)
    assert_equal "<a><b> </b><c>t</c></a>", doc.root.to_xml(save_with: 0)
  end

  def test_expanded_entities
    doc = root.XML(%(<!DOCTYPE a [<!ENTITY e "x<b/>">]><a>&e;y</a>), &:noent)
    assert_equal "<a>x<b/>y</a>", doc.root.to_xml
  end

  def test_external_entities_are_not_loaded
    Tempfile.create("secret") do |file|
      file.write("secret")
      file.flush
      doc = root.XML(%(<!DOCTYPE a [<!ENTITY e SYSTEM "file://#{file.path}">]><a>&e;</a>))
      refute_includes doc.to_xml(encoding: "UTF-8"), ">secret"
      refute_equal "secret", doc.root.text
    end
  end

  XHTML = %(<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Strict//EN" "http://www.w3.org/TR/xhtml1/DTD/xhtml1-strict.dtd">)

  def test_entities_that_are_not_loaded_are_references
    doc = root.XML(%(#{XHTML}<html><p t="a&nbsp;b">a&nbsp;b</p><p>&nbsp;<b/></p></html>), &:strict)
    first, second = doc.root.element_children.to_a
    assert_equal %(<p t="ab">a&nbsp;b</p>), first.to_xml
    assert_equal %(<p t="ab">a&nbsp;b</p>), first.to_xhtml
    assert_equal %(<p t="ab">a&nbsp;b</p>), first.to_html.chomp
    assert_equal "<p>&nbsp;<b/></p>", second.to_xml
    assert_equal ["ab", "ab"], [first["t"], first.text]
    assert_equal [27, true], doc.errors.fetch(0).then { [_1.code, _1.warning?] }

    reference = first.children[1]
    assert_instance_of root::XML::EntityReference, reference
    assert_equal ["nbsp", 5, "", "?"], [reference.name, reference.type, reference.content, reference.path]
    assert_empty reference.children
    assert_equal %w[a b], first.xpath("node()").map(&:text)
    assert_equal doc.to_xml, doc.dup.to_xml
    assert_raises(RuntimeError) { doc.canonicalize }
  end

  def test_undeclared_entities_are_references
    doc = root.XML("<a>&nbsp;&copy; b</a>")
    assert_equal "<a>&nbsp;&copy; b</a>", doc.root.to_xml
    assert_equal [26, 26], doc.errors.map(&:code)
  end

  def test_new_entity_references
    doc = root.XML("<a>x</a>")
    ["copy", "&copy;", "#169"].each { doc.root << root::XML::EntityReference.new(doc, _1) }
    doc.root << "y"
    assert_equal "<a>x&copy;&copy;&#169;y</a>", doc.root.to_xml
    doc.root.children[1].name = "reg"
    other = root.XML("<b/>")
    other.root << doc.root.children[1]
    assert_equal ["<b>&reg;</b>", 4], [other.root.to_xml, doc.root.children.size]
    assert_raises(TypeError) { root::XML::EntityReference.new("a", "b") }
  end

  def test_noblanks_keeps_space_next_to_entities
    doc = root.XML("#{XHTML}<html> <p> &nbsp; </p></html>", &:noblanks)
    assert_equal "<p> &nbsp; </p>", doc.root.child.to_xml
  end

  def test_fragments
    fragment = root::XML.fragment("<a/>text<!-- c --><b>1</b>")
    assert_instance_of root::XML::DocumentFragment, fragment
    assert_equal "<a/>text<!-- c --><b>1</b>", fragment.to_xml
    assert_equal "1", fragment.at_css("b").text
    assert_raises(root::XML::SyntaxError) { root::XML.fragment("<a>", &:strict) }
    assert_equal 1, root::XML.fragment("<a>").errors.size
  end

  def test_fragments_keep_top_level_entity_references
    fragment = root::XML.fragment("a&nbsp;b")
    assert_equal %w[text nbsp text], fragment.children.map(&:name)
    assert_equal "a&nbsp;b", fragment.to_xml
  end

  def test_markup_is_parsed_in_the_context_of_its_node
    doc = root.XML(%(<a xmlns="u" xmlns:p="v"><b/></a>))
    b = doc.root.child
    b.add_child(%(<c/><p:d p:k="1">t</p:d>))
    assert_equal %(<a xmlns="u" xmlns:p="v"><b><c/><p:d p:k="1">t</p:d></b></a>), doc.root.to_xml(save_with: 0)
    assert_equal %w[u v], b.children.map { _1.namespace.href }
    assert_equal ["u"], doc.fragment("<e/>").children.map { _1.namespace.href }
    assert_raises(root::XML::SyntaxError) { b.parse("<c>", &:strict) }
  end

  def test_nodes_take_the_default_namespace_where_they_go
    doc = root.XML(%(<a xmlns="u"/>))
    node = doc.root.add_child(root::XML::Node.new("n", doc))
    assert_equal "u", node.namespace.href
    other = root.XML("<z/>")
    other.root << node
    assert_equal %(<z><n xmlns="u"/></z>), other.root.to_xml(save_with: 0)
  end

  def test_html_nodes_in_an_xml_document
    doc = root.XML("<a/>")
    doc.root << root::HTML5("<p>x<svg/></p>").at_css("p")
    assert_equal %(<a><p xmlns:svg="http://www.w3.org/2000/svg">x<svg:svg/></p></a>), doc.root.to_xml(save_with: 0)
  end

  def test_html_nodes_with_empty_names_in_an_xml_document
    svg = root::HTML5("<svg></svg>").at_css("svg")
    svg.name = ""
    copy = root.XML("<r/>").root.add_child(svg)
    assert_equal ["", "svg"], [copy.name, copy.namespace.prefix]
    assert_equal '<svg: xmlns:svg="http://www.w3.org/2000/svg"/>', copy.to_xml
  end

  def test_subclasses
    subclass = Class.new(root::XML::Document)
    assert_instance_of subclass, subclass.parse("<a/>")
  end
end

class TestXMLParseNokogiri < Minitest::Test
  include XMLParseContract

  def root = Nokogiri
end

class TestXMLParseLobzique < Minitest::Test
  include XMLParseContract

  def root = Lobzique

  # Departures (docs/departures.md)

  def test_recovery_loses_less
    {
      "<a>1 ]]> 2</a>" => "<a>1 ]]&gt; 2</a>",
      "<a>&nbsp;&amp;</a>" => "<a>&nbsp;&amp;</a>",
      "<a b='1&#0;2'/>" => %(<a b="12"/>),
      "<a b='1\x012'/>" => %(<a b="12"/>),
      "<a><![CDATA[1\x012]]><!--1\x012--></a>" => "<a><![CDATA[12]]><!--12--></a>",
      "<a b='1' b='2'/>" => %(<a b="1"/>),
      "<!DOCTYPE a [<!ENTITY e '<b><c>1</b>'>]><a>&e;<d/></a>" => "<a><b><c>1</c></b><d/></a>"
    }.each do |input, expected|
      doc = Lobzique.XML(input)
      assert_equal expected, doc.root.to_xml(save_with: 0), input
      assert doc.errors.any?(&:fatal?), input
    end
  end

  def test_other_errors_do_not_hide_fatal_ones
    doc = Lobzique.XML("<a>#{"<p:b/>" * 200} & </a>")
    assert_equal 101, doc.errors.size
    assert_predicate doc.errors.last, :fatal?
  end

  def test_entities_are_expanded_without_noent
    doc = Lobzique.XML(%(<!DOCTYPE a [<!ENTITY e "x">]><a b="&e;">&e;</a>))
    assert_equal %(<a b="x">x</a>), doc.root.to_xml
    assert_equal %(<!DOCTYPE a [<!ENTITY e "x">]>), doc.internal_subset.to_xml
  end

  def test_entities_that_are_not_loaded_stay_with_noent
    doc = Lobzique.XML(%(<!DOCTYPE a SYSTEM "x"><a>&nbsp;</a>), &:noent)
    assert_equal "<a>&nbsp;</a>", doc.root.to_xml
  end

  def test_declared_defaults_apply_to_prefixed_attributes
    doc = Lobzique.XML(%(<!DOCTYPE a [<!ATTLIST a xmlns:p CDATA "u" p:b CDATA "1">]><a/>))
    assert_equal "1", doc.root["p:b"]
  end

  def test_entity_expansion_is_limited
    entities = (1..30).map { %(<!ENTITY e#{_1} "&e#{_1 - 1};&e#{_1 - 1};">) }.join
    doc = unstressed { Lobzique.XML(%(<!DOCTYPE a [<!ENTITY e0 "ha">#{entities}]><a>&e30;</a>)) }
    assert_equal [114], doc.errors.map(&:code)
  end
end
