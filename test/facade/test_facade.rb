# frozen_string_literal: true

require_relative "facade_helper"
require "open3"
require "rbconfig"
require "xpath"

# What the facade adds to lobzique: the root's name, and the version
# answers that Loofah and others read (docs/architecture.md, "Seams and facade").
class TestFacade < Minitest::Test
  def test_lobzique_is_nokogiri
    assert_same Nokogiri, Lobzique
    assert_equal "Nokogiri::HTML5::Document", Lobzique::HTML5::Document.name
    assert_equal "Nokogiri::XML::Element", Nokogiri::HTML5("<p>").at_css("p").class.name
  end

  def test_messages_name_nokogiri
    error = assert_raises(ArgumentError) { Nokogiri::XML::Node.new("p", Object.new) }
    assert_equal "document must be a Nokogiri::XML::Node", error.message
    assert_raises(Nokogiri::CSS::SyntaxError) { Nokogiri::HTML5("<p>").css("p[") }
  end

  def test_versions
    assert_equal "1.20.0", Nokogiri::VERSION
    assert_equal Nokogiri::VERSION, Lobzique::VERSION
    assert_equal Nokogiri::VERSION, Nokogiri::VERSION_INFO.dig("nokogiri", "version")
    assert_equal Gem.loaded_specs.fetch("lobzique").version.to_s, Nokogiri::VERSION_INFO.dig("lobzique", "version")
    # From the file: the override changes the loaded spec
    loofah = Gem::Specification.load(Gem.loaded_specs.fetch("loofah").loaded_from)
    assert loofah.dependencies.find { _1.name == "nokogiri" }.requirement.satisfied_by?(Gem::Version.new(Nokogiri::VERSION))
  end

  def test_gem
    assert_equal Gem.loaded_specs.fetch("lobzique").version, Gem.loaded_specs.fetch("lobzique-nokogiri").version
    refute_includes Gem.loaded_specs, "nokogiri"
  end

  # facade/lib/nokogiri/kernel_gem.rb
  def test_kernel_gem
    assert gem("nokogiri")
    assert gem("nokogiri", "> 1.10.8", "< 2")
    assert gem("nokogiri", "~> 1.11", require: false)
    assert Kernel.send(:gem, "nokogiri", "> 1.10.8")
    assert gem(Gem::Dependency.new("nokogiri", "> 1.10.8"))
    assert gem("loofah")
    assert_includes Kernel.private_instance_methods, :gem
  end

  def test_kernel_gem_raises
    error = assert_raises(Gem::LoadError) { gem "nokogiri", "< 1.10" }
    assert_equal "nokogiri", error.name
    assert_equal Gem::Requirement.new("< 1.10"), error.requirement
    assert_match(/lobzique-nokogiri is in its place as nokogiri-1\.20\.0/, error.message)
    error = assert_raises(Gem::LoadError) { gem "not-in-the-bundle" }
    assert_equal "not-in-the-bundle", error.name
  end

  def test_bundler_require
    lib = File.expand_path("../../lib", __dir__)
    facade = File.expand_path("../../facade/lib", __dir__)
    output, status = Open3.capture2e(RbConfig.ruby, "-I#{lib}", "-I#{facade}", "-e", 'require "lobzique-nokogiri"; print Nokogiri.equal?(Lobzique)')
    assert_predicate status, :success?, output
    assert_equal "true", output
  end

  # Loofah defines its HTML5 classes, and rails-html-sanitizer
  # Rails::HTML5::Sanitizer, only with uses_gumbo?, and escapes attributes
  # as lobzique's vendor does only with libxml2?.
  def test_introspection
    assert_predicate Nokogiri, :uses_gumbo?
    assert_predicate Nokogiri, :uses_libxml?
    assert Nokogiri.uses_libxml?("~> 2.13")
    assert Nokogiri::VersionInfo.instance.libxml2?
    refute Nokogiri.jruby?
    assert_equal [], Nokogiri.libxml2_patches
    assert_empty Nokogiri::VERSION_INFO["warnings"]
    assert_match(/\A# Nokogiri \(1\.20\.0\)\n/, Nokogiri::VersionInfo.instance.to_markdown)
  end

  def test_gumbo
    limits = %i[DEFAULT_MAX_ATTRIBUTES DEFAULT_MAX_ERRORS DEFAULT_MAX_TREE_DEPTH]
    assert_equal [400, 0, 400], limits.map { Nokogiri::Gumbo.const_get(_1) }
    deep = "<b>" * (Nokogiri::Gumbo::DEFAULT_MAX_TREE_DEPTH + 1)
    assert_raises(ArgumentError) { Nokogiri::HTML5(deep) }
    assert Nokogiri::HTML5(deep, max_tree_depth: -1)
  end

  def test_loofah_and_rails_html5
    require "rails-html-sanitizer"
    assert_predicate Loofah, :html5_support?
    assert_predicate Rails::HTML::Sanitizer, :html5_support?
    assert_operator Loofah::HTML5::Document, :<, Nokogiri::HTML5::Document
    assert_equal %(<a href="x%20y">x</a>y), Rails::HTML5::SafeListSanitizer.new.sanitize(%(<a href="x y" onclick="1">x</a><script>y</script>))
  end

  RAW_TEXT_IN_SELECT = "<select><style><img src=x onerror=alert(1)></style></select>"
  ESCAPED_IN_SELECT = "<select><style>&lt;img src=x onerror=alert(1)&gt;</style></select>"

  # facade/lib/nokogiri/loofah.rb
  def test_loofah_escapes_raw_text_in_select_once
    require "loofah"
    keep = Loofah::Scrubber.new { Loofah::Scrubber::CONTINUE }
    assert_equal ESCAPED_IN_SELECT, Loofah.html5_fragment(RAW_TEXT_IN_SELECT).scrub!(keep).to_s
    assert_equal ESCAPED_IN_SELECT, Loofah.html5_fragment(RAW_TEXT_IN_SELECT).scrub!(keep).scrub!(keep).to_s
    assert_equal ESCAPED_IN_SELECT, Loofah.html5_document(RAW_TEXT_IN_SELECT).scrub!(keep).at_css("select").to_s
    assert_equal "<select><style>a &amp; b</style></select>",
      Loofah.html5_fragment("<select><style>a &amp; b</style></select>").scrub!(keep).to_s
  end

  def test_loofah_escapes_in_a_document_scrubbed_inside_a_scrubber
    require "loofah"
    keep = Loofah::Scrubber.new { Loofah::Scrubber::CONTINUE }
    inner = nil
    outer = Loofah::Scrubber.new do
      inner ||= Loofah.html5_fragment(RAW_TEXT_IN_SELECT).scrub!(keep).to_s
      Loofah::Scrubber::CONTINUE
    end
    Loofah.html5_fragment("<p>x</p>").scrub!(outer)
    assert_equal ESCAPED_IN_SELECT, inner
  end

  def test_loofah_hook_is_removed
    require "loofah"
    assert_equal Module, Object.singleton_class.instance_method(:const_added).owner
    assert_equal "Loofah::ScrubBehavior::Node", Loofah::ScrubBehavior::Node.name
  end

  def test_parse_guesses_html
    html = "<!DOCTYPE html><html><body><p>x</p></body></html>"
    assert_kind_of Nokogiri::HTML4::Document, Nokogiri.parse(html)
    assert_equal "x", Nokogiri(html).at_css("p").text
    assert_equal "p", Nokogiri.make("<p>x</p>").name
    Nokogiri.parse(html) { |doc| assert_kind_of Nokogiri::HTML4::Document, doc }
    assert_instance_of Nokogiri::XML::Document, Nokogiri.parse("<a/>")
  end

  def test_xml_parsing
    assert_equal "Nokogiri::XML::Document", Nokogiri::XML("<a/>").class.name
    error = assert_raises(Nokogiri::XML::SyntaxError) { Nokogiri::XML("<a>", &:strict) }
    assert_equal "Nokogiri::XML::SyntaxError", error.class.name
  end

  def test_builder
    node = Nokogiri { div.classy { text "x" } }
    assert_equal %(<div class="classy">x</div>), node.to_html
    assert_equal "Nokogiri::HTML4::Document", node.document.class.name
    assert_equal "Nokogiri::XML::Builder", Nokogiri::XML::Builder.name
  end

  # What lobzique leaves out raises with a reason, not NoMethodError.
  def test_unsupported_methods
    [
      ["Nokogiri::XML.RelaxNG", -> { Nokogiri::XML::RelaxNG("<a/>") }],
      ["Nokogiri.XSLT", -> { Nokogiri::XSLT("<a/>") }],
      ["Nokogiri::CSS.parse", -> { Nokogiri::CSS.parse("p") }],
      ["Nokogiri.Slop", -> { Nokogiri::Slop("<a/>") }]
    ].each do |name, call|
      error = assert_raises(NotImplementedError, name, &call)
      assert_match(/\A#{Regexp.escape(name)} isn't supported: the nokogiri facade is lobzique/, error.message)
      assert_match(/lobzique's seams/, error.message)
    end
  end

  def test_unsupported_instance_methods
    xml = Nokogiri::XML(%(<!DOCTYPE a [<!ELEMENT a ANY><!ENTITY e "x">]><a/>))
    html = Nokogiri::HTML5("<!DOCTYPE html><p>")
    dtd = xml.internal_subset
    [
      ["Nokogiri::XML::Document#validate", -> { xml.validate }],
      ["Nokogiri::HTML5::Document#validate", -> { html.validate }],
      ["Nokogiri::XML::Document#create_entity", -> { xml.create_entity("e", 1, nil, nil, "x") }],
      ["Nokogiri::XML::Document#slop!", -> { xml.slop! }],
      ["Nokogiri::XML::Document#do_xinclude", -> { xml.do_xinclude }],
      ["Nokogiri::XML::Element#do_xinclude", -> { xml.root.do_xinclude(0, safe_copy: false) { |options| options.nonet } }],
      ["Nokogiri::XML::Document#create_external_subset", -> { xml.create_external_subset("a", nil, "a.dtd") }],
      ["Nokogiri::XML::Element#description", -> { html.at_css("p").description }],
      ["Nokogiri::XML::DTD#validate", -> { dtd.validate(xml) }],
      ["Nokogiri::XML::DTD#each", -> { dtd.map { |name, _| name } }],
      *%i[attributes elements entities keys notations].map { |name| ["Nokogiri::XML::DTD##{name}", -> { dtd.public_send(name) }] }
    ].each do |name, call|
      error = assert_raises(NotImplementedError, name, &call)
      assert_match(/\A#{Regexp.escape(name)} isn't supported: the nokogiri facade is lobzique/, error.message)
    end
  end

  def test_nil_where_nokogiri_needs_no_dtd
    doc = Nokogiri::XML("<a/>")
    assert_nil doc.validate
    assert_nil doc.root.description
  end

  def test_html_parsing_is_not_stubbed
    assert_kind_of Nokogiri::HTML4::Document, Nokogiri::HTML4::Document.parse("<p>")
    assert_kind_of Nokogiri::HTML5::Document, Nokogiri::HTML5::Document.read_memory("<p>")
    assert_kind_of Nokogiri::HTML4::DocumentFragment, Nokogiri::HTML4::DocumentFragment.parse("<p>")
    assert_kind_of Nokogiri::HTML5::DocumentFragment, Nokogiri::HTML5::DocumentFragment.parse("<p>")
  end

  # Capybara's rack_test driver finds elements with the xpath gem, whose
  # `css` calls Nokogiri::CSS.xpath_for
  def test_xpath_gem_expressions
    doc = Nokogiri::HTML5("<div><p class=a>x</p><p>y</p></div><p class=a>z</p>")
    assert_equal ["//p[contains(concat(' ',normalize-space(@class),' '),' a ')]"], Nokogiri::CSS.xpath_for("p.a")
    assert_equal %w[x z], doc.xpath(XPath.css("p.a").to_s).map(&:text)
    assert_equal %w[x], doc.xpath(XPath.descendant(:div).css("p.a, span").to_s).map(&:text)
    assert_equal %w[y], doc.xpath(XPath.css("p")[XPath.string.n.is("y")].to_s).map(&:text)
  end

  def test_unsupported_constants
    %w[
      Nokogiri::HTML4::SAX Nokogiri::XSLT
      Nokogiri::CSS::Node Nokogiri::HTML::NamedCharacters
    ].each do |name|
      error = assert_raises(NameError, name) { Object.const_get(name) }
      assert_match(/\A#{Regexp.escape(name.sub("::HTML::", "::HTML4::"))} isn't supported: the nokogiri facade is lobzique/, error.message)
    end
    assert_nil defined?(Nokogiri::HTML4::SAX)
    assert_raises(NameError) { Class.new(Nokogiri::HTML4::SAX::Parser) }
    error = assert_raises(NameError) { Nokogiri::XML::NoSuchThing }
    assert_match(/uninitialized constant Nokogiri::XML::NoSuchThing/, error.message)
  end

  def test_lobzique_first_is_refused
    lib = File.expand_path("../../lib", __dir__)
    facade = File.expand_path("../../facade/lib", __dir__)
    _, error, status = Open3.capture3(RbConfig.ruby, "-I#{lib}", "-I#{facade}", "-e", 'require "lobzique"; require "nokogiri"')
    refute_predicate status, :success?
    assert_match(/lobzique was loaded before the nokogiri facade/, error)
  end
end
