# frozen_string_literal: true

require "test_helper"
require "nokogiri"
require "stringio"
require "timeout"

# Parsing and serializing through Nokogiri::HTML5's entry points, adapted
# from test/fixtures/nokogiri/html5/test_api.rb, test_quirks_mode.rb and
# test_serialize.rb to walk children until CSS and XPath land. The tree and
# output themselves are compared on whole corpora by script/differential.
module ParsingContract
  def test_convenience_methods
    html = "<!DOCTYPE html><p>hi"
    expected = root::HTML5::Document.parse(html).to_html
    assert_equal expected, root::HTML5.parse(html).to_html
    assert_equal expected, root.HTML5(html).to_html
    assert_equal root::HTML5::DocumentFragment.parse("<div><p>hi</div>").to_html,
      root::HTML5.fragment("<div><p>hi</div>").to_html
  end

  def test_parsed_documents
    doc = root::HTML5("<!DOCTYPE html><p>hi")
    assert_instance_of root::HTML5::Document, doc
    assert_equal "UTF-8", doc.encoding
    assert_nil root::HTML5::Document.new.encoding
    assert_predicate doc, :html?
    assert_equal root::HTML5::QuirksMode::NO_QUIRKS, doc.quirks_mode
    assert_equal root::HTML5::QuirksMode::QUIRKS, root::HTML5("<p>").quirks_mode
    assert_nil root::HTML5::Document.new.quirks_mode
    assert_predicate doc.internal_subset, :html5_dtd?
  end

  def test_url_and_errors
    url = "http://example.com"
    assert_nil root::HTML5("<p>hi").url
    assert_equal url, root::HTML5("<p>hi", url).url
    assert_equal url, root::HTML5("<p>hi", url: url).url
    assert_empty root::HTML5("<p>hi").errors

    errors = root::HTML5("<p>hi", url, max_errors: 1).errors
    assert_equal 1, errors.length
    assert_instance_of root::XML::SyntaxError, errors[0]
    assert_equal [url, 1, 2], [errors[0].file, errors[0].line, errors[0].level]
    assert_operator root::HTML5("<p>\n</b></i>", max_errors: -1).errors.length, :>, 2
    assert_equal "#fragment", root::HTML5.fragment("</b>", max_errors: 1).errors[0].file
  end

  def test_lines
    lines = ->(html) { root::HTML5(html).xpath("//node()").reject { _1.type == 14 }.map { [_1.name, _1.line] } }

    assert_equal [["html", 2], ["head", 4], ["body", 4], ["p", 4], ["text", 5], ["comment", 6], ["text", 8], ["i", 8]],
      lines.call("<!DOCTYPE html>\n<html>\n\n<p\nclass='a'>\nb<!--\n\n-->c<i\n>")
    assert_equal [["html", 3], ["head", 3], ["body", 3], ["text", 3]], lines.call("\n\nfoo")
    assert_equal [["html", 3], ["head", 3], ["body", 3]], lines.call("\n\n")
    assert_equal [["html", 1], ["head", 1], ["body", 1], ["text", 2], ["table", 1], ["tbody", 4], ["tr", 4]],
      lines.call("<table\n>\nfoo\n<tr>")
    assert_equal [2, 3], root::HTML5.fragment("\n<p class=a>\n<i>").css("p, i").map(&:line)
    assert_equal 2, root::HTML5("\n<p class=a>").at_css("p").attribute_nodes.first.line
  end

  def test_lines_of_cloned_formatting_elements
    lines = ->(html) { root::HTML5(html).css("b").map(&:line) }

    assert_equal [1, 1, 1], lines.call("<p><b>\n<p>\n<p>x")
    assert_equal [1, 2, 1, 2], lines.call("<p><b>\n<b>\n<p>x")
    assert_equal [1, 1], lines.call("<b>\n<p>\n</b>x")
    assert_equal [1, 1, 2, 1], lines.call("<p><b>\n<p><b>\nx</b>\n<p>y")
  end

  def test_parse_encoding
    utf8 = "<!DOCTYPE html><body><p>おはようございます"
    shift_jis = utf8.encode(Encoding::SHIFT_JIS)
    raw = shift_jis.dup.force_encoding(Encoding::ASCII_8BIT)

    assert_match(/おはようございます/, root::HTML5(utf8).to_s)
    assert_match(/おはようございます/, root::HTML5(shift_jis).to_s)
    refute_match(/おはようございます/, root::HTML5(raw).to_s)
    assert_match(/おはようございます/, root::HTML5(raw, nil, Encoding::SHIFT_JIS).to_s)
    assert_match(/おはようございます/, root::HTML5(raw, encoding: Encoding::SHIFT_JIS).to_s)
    assert_match(/おはようございます/, root::HTML5.fragment(raw, encoding: Encoding::SHIFT_JIS).to_s)
  end

  def test_serialization_encoding
    frag = root::HTML5.fragment("<span>아는 길도 물어가라</span>")
    html = frag.serialize(encoding: "US-ASCII")
    assert_equal "<span>&#xc544;&#xb294; &#xae38;&#xb3c4; &#xbb3c;&#xc5b4;&#xac00;&#xb77c;</span>", html
    assert_equal Encoding::US_ASCII, html.encoding
    assert_equal "<span>아는 길도 물어가라</span>", root::HTML5.fragment(html).serialize
    assert_equal Encoding::UTF_8, root::HTML5("<p>").to_html.encoding
    assert_equal "", root::HTML5.fragment("").to_html
  end

  def test_io_and_memory
    assert_equal "<html><head></head><body><p>x</p></body></html>",
      root::HTML5::Document.read_io(StringIO.new("<p>x")).to_html
    assert_equal "<html><head></head><body><p>x</p></body></html>",
      root::HTML5::Document.read_memory("<p>x").to_html
    assert_raises(ArgumentError) { root::HTML5::Document.read_io("<p>") }
    assert_raises(ArgumentError) { root::HTML5::Document.read_memory(StringIO.new) }
    assert_raises(ArgumentError) { root::HTML5::Document.parse(Object.new) }
  end

  def test_noscript
    html = "<!DOCTYPE html><body><noscript><p>x</p></noscript>"
    assert_match "<noscript><p>x</p></noscript>", root::HTML5(html).to_html
    assert_match "<noscript><p>x</p></noscript>",
      root::HTML5(html, parse_noscript_content_as_text: true).to_html
    noscript = body(root::HTML5(html, parse_noscript_content_as_text: true)).children[0]
    assert_predicate noscript.children[0], :text?
  end

  # Nokogiri 1.19.5 escapes noscript text unless the document parses
  # noscript content as text, and fragments parse it as their document does
  def test_noscript_text_is_escaped_unless_parsed_as_text
    escaped = "<noscript>&lt;/noscript&gt;&lt;img src=x&gt;</noscript>"
    literal = "<noscript><p>&lt;/noscript&gt;</p></noscript>"
    assert_equal escaped, root::HTML5.fragment(escaped).to_html
    assert_equal escaped, body(root::HTML5("<body>#{escaped}")).children[0].to_html
    assert_equal literal, root::HTML5.fragment(literal, parse_noscript_content_as_text: true).to_html
    as_text = root::HTML5("<body>#{literal}", parse_noscript_content_as_text: true)
    assert_equal literal, body(as_text).children[0].to_html
    created = root::HTML5::DocumentFragment.new(root::HTML5::Document.new, literal, parse_noscript_content_as_text: true)
    assert_equal literal, created.to_html

    doc = root::HTML5("<body>", parse_noscript_content_as_text: true)
    assert_equal escaped, doc.fragment(escaped).to_html
    assert_raises(ArgumentError) do
      root::HTML5::DocumentFragment.new(doc, escaped, parse_noscript_content_as_text: false)
    end

    fresh = root::HTML5::Document.new
    assert_raises(ArgumentError) do
      root::HTML5::DocumentFragment.new(fresh, escaped, parse_noscript_content_as_text: true, max_tree_depth: 0)
    end
    assert_equal escaped, root::HTML5::DocumentFragment.new(fresh, escaped, parse_noscript_content_as_text: false).to_html
  end

  def test_angle_brackets_in_attribute_values_are_escaped
    assert_equal %(<a href="javascript:&quot;&lt;&gt;&quot;"></a>),
      root::HTML5.fragment(%(<a href='javascript:"<>"'></a>)).to_html
  end

  def test_limits
    assert_equal "Document tree depth limit exceeded",
      assert_raises(ArgumentError) { root::HTML5("<div>" * 399) }.message
    root::HTML5("<div>" * 398)
    root::HTML5("<div>" * 1000, max_tree_depth: -1)
    assert_raises(ArgumentError) { root::HTML5.fragment("<div>" * 401) }
    root::HTML5.fragment("<div>" * 400)

    many = (1..401).map { "a#{_1}" }.join(" ")
    assert_equal "Attributes per element limit exceeded",
      assert_raises(ArgumentError) { root::HTML5("<p #{many}>") }.message
    root::HTML5("<p #{many}>", max_attributes: 401)
    assert_raises(ArgumentError) { root::HTML5("<p a b>", max_attributes: 1) }
  end

  def test_cloned_formatting_elements_are_limited
    html = ->(clones) { "<p><b class=#{"y" * 10_000}>" + "<p>x" * clones }
    [:parse, :fragment].each do |method|
      root::HTML5.public_send(method, html.call(3552))
      error = assert_raises(ArgumentError) { root::HTML5.public_send(method, html.call(3553)) }
      assert_equal "Cloned formatting elements limit exceeded", error.message
    end
    unlimited = root::HTML5(html.call(4000), max_tree_depth: -1)
    assert_equal 4001, unlimited.css("b").size
  end

  # Many chunks of input. Compared as HTML, since a Ruby object per node is
  # slow under GC.stress
  def test_large_inputs
    html = "<div>#{"<p>large</p>" * 100_000}</div>"
    assert_equal "<html><head></head><body>#{html}</body></html>", root::HTML5(html).to_html
    assert_equal html, root::HTML5.fragment(html).to_html
    assert_equal [html], body(root::HTML5("<body>")).parse(html).map(&:to_html)
    assert_raises(ArgumentError) { root::HTML5(html + "<div>" * 399) }
  end

  def test_fragment_contexts
    assert_equal "<tbody><tr><td>x</td></tr></tbody>",
      root::HTML5.fragment("<td>x</td>", context: "table").to_html
    path = root::HTML5.fragment("<path/>", context: "svg").children[0]
    assert_equal ["path", "svg"], [path.name, path.namespace.prefix]
    assert_equal "Invalid context namespace 'foo:bar'",
      assert_raises(ArgumentError) { root::HTML5.fragment("x", context: "foo:bar") }.message
  end

  def test_fragment_context_ancestor_with_non_string_name_raises_type_error
    ancestor = Struct.new(:name, :parent) { def element? = true }.new(12345, nil)
    context = Struct.new(:parent) {
      def element? = false
      def name = "div"
      def namespace = nil
    }.new(ancestor)
    assert_raises(TypeError) do
      root::HTML5::DocumentFragment.new(root::HTML5::Document.new, "<p>hi</p>", context: context)
    end
  end

  def test_fragment_from_node_drops_nested_forms
    form = body(root::HTML5("<!DOCTYPE html><form><span></span></form>")).children[0]
    frag = form.children[0].fragment("<form>Nested forms should be ignored</form>")
    assert_instance_of root::HTML5::DocumentFragment, frag
    assert_equal 1, frag.children.length
    assert_predicate frag.children[0], :text?

    span = body(root::HTML5("<!DOCTYPE html><span></span>")).children[0]
    assert_equal "form", span.fragment("<form></form>").children[0].name
  end

  def test_fragment_context_of_a_non_element_is_its_own_name
    doc = root::HTML5("<!DOCTYPE html><form><svg xlink:href=x><g class=c>t</g></svg></form>")
    href, klass = doc.at_css("svg").attribute_nodes[0], doc.at_css("g").attribute_nodes[0]
    text = doc.at_css("g").children[0]
    fragment = ->(context) { root::HTML5::DocumentFragment.new(doc, "<td>x</td><form></form>", context) }

    assert_equal "x", fragment.call(text).to_html
    assert_equal "x", fragment.call(klass).to_html
    assert_equal 'Unexpected namespace URI "http://www.w3.org/1999/xlink"',
      assert_raises(ArgumentError) { fragment.call(href) }.message
  end

  def test_fragment_in_annotation_xml
    ["MathML-Presentation", "text/html"].zip(["math", nil]).each do |encoding, prefix|
      math = body(root::HTML5("<!DOCTYPE html><math><annotation-xml encoding='#{encoding}' /></math>")).children[0]
      mi = math.children[0].fragment("<mi>x</mi>").children[0]
      assert_equal ["mi", prefix], [mi.name, mi.namespace&.prefix]
    end
  end

  def test_fragment_quirks_mode
    input = "<p><table>"
    no_quirks = "<p></p><table></table>"
    quirks = "<p><table></table></p>"

    assert_nil root::HTML5::DocumentFragment.new(root::HTML5::Document.new).quirks_mode
    div = body(root::HTML5("<div>")).children[0]
    assert_equal [root::HTML5::QuirksMode::QUIRKS, quirks],
      div.fragment(input).then { [_1.quirks_mode, _1.to_html] }
    assert_equal [root::HTML5::QuirksMode::NO_QUIRKS, no_quirks],
      root::HTML5::DocumentFragment.new(div.document, input, "body").then { [_1.quirks_mode, _1.to_html] }
    div = body(root::HTML5("<!DOCTYPE html><div>")).children[0]
    assert_equal no_quirks, div.fragment(input).to_html
    assert_equal no_quirks, root::HTML5("<div>").fragment(input).to_html
  end

  def test_foreign_content
    svg = body(root::HTML5("<svg xlink:href=x><![CDATA[a<b]]></svg>")).children[0]
    assert_equal ["svg", "http://www.w3.org/2000/svg"], [svg.namespace.prefix, svg.namespace.href]
    attr = svg.attribute_nodes[0]
    assert_equal ["href", "xlink", "x"], [attr.name, attr.namespace.prefix, attr.value]
    assert_equal "a<b", svg.children[0].content
    assert_nil body(svg.document).namespace
  end

  def test_template_contents_are_children
    template = root::HTML5("<template><p>x</p></template>").children[0].children[0].children[0]
    assert_equal ["template", "p"], [template.name, template.children[0].name]
  end

  def test_initial_linefeed
    html = "<!DOCTYPE html><div><pre>\n\nx</pre><textarea>\nx</textarea><listing>x</listing></div>"
    div = body(root::HTML5(html)).children[0]
    assert_equal "<pre>\nx</pre><textarea>x</textarea><listing>x</listing>", div.inner_html
    assert_equal "<pre>\n\nx</pre><textarea>x</textarea><listing>x</listing>",
      div.inner_html(preserve_newline: true)
    assert_equal "\n\nx", div.children[0].inner_html(preserve_newline: true)
  end

  def test_content
    doc = root::HTML5("<!DOCTYPE html><!--c--><p>a<b>b</b><!--d-->c</p>")
    assert_equal "abc", doc.content
    assert_equal "abc", body(doc).children[0].content
    assert_equal "c", doc.children[1].content
  end

  def test_subclasses_are_initialized_once_and_decorated
    decorator = Module.new
    node_class = root::XML::Node
    klass = Class.new(root::HTML5::Document) do
      attr_reader :initialized_count

      define_method(:initialize) do |*args|
        super(*args)
        @initialized_count = (@initialized_count || 0) + 1
        decorators(node_class) << decorator
      end
    end
    doc = klass.parse("<p>x")
    assert_instance_of klass, doc
    assert_equal 1, doc.initialized_count
    assert_kind_of decorator, body(doc).children[0]
    assert_kind_of decorator, body(doc).children[0].children[0]
  end

  private

  def body(document)
    document.children.find(&:element?).children.find { _1.name == "body" }
  end
end

class TestParsingNokogiri < Minitest::Test
  include ParsingContract

  def root = Nokogiri
end

class TestParsingLobzique < Minitest::Test
  include ParsingContract

  def root = Lobzique

  # A departure: Nokogiri raises Encoding::UndefinedConversionError and
  # InvalidByteSequenceError
  def test_bytes_invalid_in_the_declared_encoding_are_replaced
    undefined = "<meta charset=windows-1252><p>a\x81b".b
    assert_equal "a\uFFFDb", root::HTML5(undefined).at_css("p").content
    invalid = "<meta charset=utf-16le><p>a\xFF".b
    assert_predicate root::HTML5(invalid).to_html, :valid_encoding?
    assert_equal "a\uFFFD", root::HTML5.fragment("<meta charset=shift_jis>a\x81".b).content
  end

  # A departure: gumbo makes a CDATA node of a section and the text around
  # it, which to_html writes raw (docs/departures.md)
  def test_cdata_sections_are_text
    html = "<svg>]]&gt;&lt;img src=x onerror=alert(1)&gt;<![CDATA[a<b]]></svg>"
    svg = root::HTML5.fragment(html).children[0]
    assert_equal ["text"], svg.children.map(&:name)
    assert_equal "<svg>]]&gt;&lt;img src=x onerror=alert(1)&gt;a&lt;b</svg>", svg.to_html
    assert_equal svg.to_html, root::HTML5.fragment(svg.to_html).to_html
  end

  # A departure: Node#parse parses noscript content as its document did,
  # where Nokogiri uses libxml2's parser (docs/departures.md)
  def test_node_parse_follows_the_documents_noscript_mode
    escaped = "<noscript>&lt;/noscript&gt;&lt;img src=x&gt;</noscript>"
    doc = Lobzique::HTML5("<body>", parse_noscript_content_as_text: true)
    assert_equal escaped, body(doc).parse(escaped).to_html
    assert_equal escaped, body(Lobzique::HTML5("<body>")).parse(escaped).to_html
  end

  # HTML4 documents parse and serialize noscript content as markup
  # (docs/architecture.md, "HTML4 names")
  def test_html4_documents_keep_noscript_content_as_markup
    escaped = "<noscript>&lt;/noscript&gt;&lt;img src=x&gt;</noscript>"
    doc = Lobzique::HTML4::Document.new
    assert_equal escaped, Lobzique::HTML5::DocumentFragment.new(doc, escaped).to_html
    assert_raises(ArgumentError) do
      Lobzique::HTML5::DocumentFragment.new(doc, escaped, parse_noscript_content_as_text: true)
    end
  end

  # A departure: html5ever's messages, not gumbo's (docs/departures.md)
  def test_error_messages_are_html5evers
    error = Lobzique::HTML5("<p>", max_errors: 1).errors[0]
    assert_equal "1:0: ERROR: Unexpected token", error.to_s
  end

  # A departure: one Namespace object per prefix and URI, not per libxml2 xmlNs
  def test_equal_namespaces_are_one_object
    first, second = Lobzique::HTML5.fragment("<svg></svg><svg></svg>").children.to_a
    assert_same first.namespace, second.namespace
    refute_same first.namespace, Lobzique::HTML5.fragment("<svg></svg>").children[0].namespace
  end

  # A departure: interrupts are handled between chunks of input, as between
  # Ruby calls. Ruby gives the timeout's thread its turn once the parsing
  # one has used its 100 ms time slice, so the parse must outlast that.
  def test_timeout_interrupts_a_long_parse
    html = "<p>large</p>" * 1_000_000
    assert_raises(Timeout::Error) { Timeout.timeout(0.001) { Lobzique::HTML5(html) } }
    assert_raises(Timeout::Error) { Timeout.timeout(0.001) { Lobzique::HTML5.fragment(html) } }
  end
end
