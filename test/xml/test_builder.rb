# frozen_string_literal: true

require "test_helper"
require "nokogiri"

# Builder and adding namespace definitions, where Nokogiri's suites
# (test/facade/test_nokogiri_builder.rb) don't look. The same tests run
# against Nokogiri.
module XMLBuilderContract
  SVG = "http://www.w3.org/2000/svg"

  def build(**options, &block) = root::XML::Builder.new(options, &block).doc.root

  def compact(node) = node.to_xml(save_with: root::XML::Node::SaveOptions::AS_XML | root::XML::Node::SaveOptions::NO_DECLARATION).chomp

  def names(node) = node.xpath("descendant-or-self::*").map { |n| [n.name, n.namespace&.prefix, n.namespace&.href] }

  def test_children_inherit_the_namespace
    feed = build do |xml|
      xml["a"].feed("xmlns:a" => "urn:a", "xmlns:b" => "urn:b") do
        xml.entry("b:id" => "1")
        xml["b"].item { xml.leaf }
      end
    end
    assert_equal '<a:feed xmlns:a="urn:a" xmlns:b="urn:b"><a:entry b:id="1"/><b:item><b:leaf/></b:item></a:feed>', compact(feed)
    assert_equal "1", feed.at_xpath("//@b:id").value
  end

  def test_without_inheritance
    feed = build(namespace_inheritance: false) do |xml|
      xml["a"].feed("xmlns:a" => "urn:a") { xml.entry }
    end
    assert_equal '<a:feed xmlns:a="urn:a"><entry/></a:feed>', compact(feed)
  end

  def test_an_undeclared_default_namespace_stops_inheritance
    feed = build do |xml|
      xml.feed("xmlns" => "urn:a") do
        xml.entry("xmlns" => "") { xml.leaf }
      end
    end
    assert_equal '<feed xmlns="urn:a"><entry xmlns=""><leaf/></entry></feed>', compact(feed)
    assert_equal ["feed"], feed.document.xpath("//a:*", "a" => "urn:a").map(&:name)
    assert_equal %w[entry leaf], feed.document.xpath("//*[namespace-uri()='']").map(&:name)
  end

  def test_with_adds_to_a_node
    doc = root::XML('<r xmlns:x="urn:x"><a/></r>')
    root::XML::Builder.with(doc.at_xpath("//a")) do |xml|
      xml["x"].b("t") { xml << "<c/>" }
      xml.cdata "<"
      xml.comment "!"
    end
    assert_equal '<r xmlns:x="urn:x"><a><x:b>t<x:c/></x:b><![CDATA[<]]><!--!--></a></r>', compact(doc.root)
  end

  def test_undefined_prefix
    error = assert_raises(ArgumentError) { build { |xml| xml["x"].a } }
    assert_equal 'Namespace prefix "x" has not been defined', error.message
  end

  def test_a_prefix_in_scope_keeps_its_href
    child = root::XML('<r xmlns:x="urn:x"><a/></r>').root.child
    assert_equal "urn:x", child.add_namespace_definition("x", "urn:other").href
    assert_equal "urn:x", child.add_namespace_definition("x", nil).href
    assert_empty child.namespace_definitions
  end

  def test_definitions_for_attributes_and_text
    doc = root::XML('<r><a b="1">t</a></r>')
    a = doc.root.child
    a.attribute("b").add_namespace_definition("x", "urn:x")
    a.child.add_namespace_definition("y", "urn:y")
    assert_equal '<r><a xmlns:x="urn:x" xmlns:y="urn:y" x:b="1">t</a></r>', compact(doc.root)
    assert_nil doc.create_comment("c").tap { |c| doc.add_child(c) }.add_namespace_definition("z", "urn:z")
  end

  def test_namespace_is_defined_only_if_its_prefix_is_not_in_scope
    doc = root::XML('<r xmlns:x="urn:x"><a xmlns:x="urn:y"/></r>')
    x = doc.root.namespace_definitions.first
    a = doc.root.child
    a.namespace = x
    assert_equal ["urn:x", ["urn:y"]], [a.namespace.href, a.namespace_definitions.map(&:href)]
    b = doc.create_element("b")
    b.namespace = x
    assert_equal %w[x urn:x], [b.namespace.prefix, b.namespace.href]
    assert_equal '<x:b xmlns:x="urn:x"/>', compact(b)
    b.namespace = nil
    assert_nil b.namespace
  end

  def test_namespace_must_be_one_of_the_document
    doc = root::XML('<r xmlns="urn:r"/>')
    other = root::XML('<r xmlns="urn:r"/>').root.namespace
    assert_equal "namespace must be declared on the same document", assert_raises(ArgumentError) { doc.root.namespace = other }.message
    assert_match(/\AString can't be coerced into \w+::XML::Namespace\z/, assert_raises(TypeError) { doc.root.namespace = "urn:r" }.message)
  end

  def test_default_namespace_of_an_element_in_an_html_document
    [root::HTML5::Document.new, root::HTML4::Document.new].each do |doc|
      svg = doc.create_element("svg", "xmlns" => SVG)
      svg.add_child(doc.create_element("g"))
      assert_equal [["svg", nil, SVG], ["g", nil, SVG]], names(svg)
      assert_equal %(<svg xmlns="#{SVG}"><g/></svg>), compact(svg)
      copy = root::XML("<r/>").root.add_child(svg)
      assert_equal %(<svg xmlns="#{SVG}"><g/></svg>), compact(copy)
    end
  end

  def test_xml_element_moved_into_an_html_document
    svg = root::XML(%(<svg xmlns="#{SVG}"><s:g xmlns:s="#{SVG}"/></svg>)).root
    moved = root::HTML5("<p></p>").at_css("p").add_child(svg)
    assert_equal [["svg", nil, SVG], ["g", "s", SVG]], names(moved)
    assert_equal "<svg><g></g></svg>", moved.to_html
  end

  def test_html_builder
    builder = root::HTML5::Builder.new do |doc|
      doc.html { doc.body(onload: "f()") { doc.span.bold.thing!("a & b") } }
    end
    assert_includes builder.to_html, '<html><body onload="f()"><span class="bold" id="thing">a &amp; b</span></body></html>'
  end

  def test_blocks_without_arguments_reach_the_context
    @text = "x"
    text = @text
    doc = root::XML::Builder.new { a { b_ text } }.doc
    assert_equal "<a><b>x</b></a>", compact(doc.root)
  end
end

class TestXMLBuilderNokogiri < Minitest::Test
  include XMLBuilderContract

  def root = Nokogiri
end

class TestXMLBuilderLobzique < Minitest::Test
  include XMLBuilderContract

  def root = Lobzique

  # A departure: names are UTF-8 (docs/departures.md)
  def test_namespaces_must_be_utf8
    node = Lobzique::XML("<r/>").root
    assert_raises(ArgumentError) { node.add_namespace_definition("x", "\xff") }
    assert_raises(ArgumentError) { node.add_namespace_definition("\xff", "urn:x") }
  end

  def test_namespace_objects_survive_gc_and_compaction
    doc = Lobzique::XML('<r xmlns="urn:r"/>')
    id = doc.root.namespace.object_id
    GC.start
    GC.compact if GC.respond_to?(:compact)
    assert_equal id, doc.root.namespace.object_id
  end
end
