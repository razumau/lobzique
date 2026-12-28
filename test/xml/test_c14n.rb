# frozen_string_literal: true

require_relative "../test_helper"
require "nokogiri"
require "openssl"

# libxml2's canonicalization cases: the examples of the W3C specifications,
# the W3C interop cases for Canonical XML 1.1 and Merlin Hughes's.
module C14NVectorTests
  FIXTURES = File.expand_path("../fixtures/libxml2/c14n", __dir__)
  MODES = {
    "without-comments" => [:XML_C14N_1_0, false],
    "with-comments" => [:XML_C14N_1_0, true],
    "exc-without-comments" => [:XML_C14N_EXCLUSIVE_1_0, false],
    "1-1-without-comments" => [:XML_C14N_1_1, false]
  }.freeze

  # What the XPath of the cases asks of a node, attribute or namespace
  Item = Data.define(:object, :parent) do
    def namespace? = !object.respond_to?(:node_type)

    def text? = !namespace? && (object.text? || object.cdata?)

    def element?(name, uri = nil) = !namespace? && element_named?(object, name, uri)

    def parent?(name, uri = nil) = element_named?(parent, name, uri)

    def within?(name, uri = nil) = element?(name, uri) || ancestors.any? { element_named?(_1, name, uri) }

    # XPath's name(), namespace-uri() and string()
    def name
      return object.prefix.to_s if namespace?
      return "" unless object.element? || attribute?(object) || object.processing_instruction?

      [object.processing_instruction? ? nil : object.namespace&.prefix, object.node_name].compact.join(":")
    end

    def uri = namespace? ? "" : uri_of(object)

    def parent_uri = uri_of(parent)

    def string = namespace? ? object.href : object.content

    def depth = ancestors.size + 1

    def ancestors = parent.document? ? [parent] : [parent, *parent.ancestors]

    private

    def attribute?(node) = node.node_type == Nokogiri::XML::Node::ATTRIBUTE_NODE

    def uri_of(node) = (node.element? || attribute?(node)) ? node.namespace&.href.to_s : ""

    def element_named?(node, name, uri) = node.element? && node.node_name == name && node.namespace&.href == uri
  end

  IETF = "http://www.ietf.org"
  BAR, FOO, BAZ = %w[bar foo baz].map { "http://example.org/#{_1}" }
  E3 = lambda do |item|
    item.element?("e1", IETF) || (item.parent?("e1", IETF) && !item.text? && !item.element?("e2")) || item.within?("e3")
  end

  # In the order of merlin-c14n-two-00 to -08, repeated by the exclusive cases
  MERLIN = [
    ->(_) { true },
    lambda do |item|
      {"bar" => BAR, "foo" => FOO, "baz" => BAZ}.all? { |name, uri| item.name != name || item.parent?("Something", uri) } &&
        (item.name != "" || item.text?)
    end,
    ->(item) { item.text? || item.uri != "" || item.string == item.parent_uri },
    ->(item) { !item.element?("Something", FOO) && (item.text? || item.uri != "" || item.string == item.parent_uri) },
    ->(item) { !item.namespace? },
    ->(item) { item.text? || item.uri != "" },
    ->(item) { item.namespace? },
    ->(item) { item.string == item.parent_uri },
    ->(item) { item.text? || item.uri != "" || (item.name == "" && item.depth.odd?) }
  ].freeze

  NODE_SETS = {
    "example-7" => E3, "example-8" => E3, "xmlbase-c14n11spec-102" => E3, "xmlbase-c14n11spec2-102" => E3,
    "xmlbase-c14n11spec3-102" => ->(item) { item.element?("a") || item.within?("d") },
    "xmlbase-prop-1" => ->(item) { item.within?("c14n11XmlBaseDoc1", IETF) && !item.within?("e2", IETF) },
    "xmlbase-prop-7" => lambda do |item|
      item.within?("c14n11XmlBaseDoc1", IETF) && !item.within?("e1", IETF) && !item.within?("e2", IETF)
    end,
    "without-comments/test-0" => ->(item) { item.text? },
    "without-comments/test-1" => ->(item) { item.within?("X509Data", "http://www.w3.org/2000/09/xmldsig#") },
    "without-comments/test-2" => ->(item) { item.within?("elem2", "http://example.net") },
    "exc-without-comments/test-2" => ->(item) { item.within?("SignedInfo", "http://www.w3.org/2000/09/xmldsig#") },
    **%w[without-comments/test-3 exc-without-comments/test-0 exc-without-comments/test-1]
      .to_h { |name| [name, ->(item) { item.within?("e6") }] },
    **{"xmlbase-prop-2" => %w[e1], "xmlbase-prop-3" => %w[e11], "xmlbase-prop-4" => %w[e111],
       "xmlbase-prop-5" => %w[e21], "xmlbase-prop-6" => %w[e3], "xmlid-prop-1" => %w[e1],
       "xmlid-prop-2" => %w[e11 e12], "xmllang-prop-1" => %w[e1], "xmllang-prop-2" => %w[e2],
       "xmllang-prop-3" => %w[e11], "xmllang-prop-4" => %w[e11 e12], "xmlspace-prop-1" => %w[e1],
       "xmlspace-prop-2" => %w[e2], "xmlspace-prop-3" => %w[e11], "xmlspace-prop-4" => %w[e11 e12]}
      .transform_values { |names| ->(item) { names.any? { |name| item.within?(name, IETF) } } }
  }.freeze

  def self.node_set(id)
    return NODE_SETS[id] || NODE_SETS.fetch(File.basename(id)) unless id =~ /merlin-c14n-two-(\d+)/

    chosen = MERLIN.fetch($1.to_i % MERLIN.size)
    ->(item) { item.within?("Something", BAR) && chosen.call(item) }
  end

  Dir.glob("result/*/*", base: FIXTURES).sort.each do |result|
    id = result.delete_prefix("result/")
    define_method(:"test_#{id}") do
      directory, = id.split("/")
      mode, with_comments = MODES.fetch(directory)
      source = File.join(FIXTURES, "test", id)
      # An external entity, which lobzique never loads
      xml = File.binread("#{source}.xml").sub('SYSTEM "world.txt"', '"world"')
      doc = root::XML(xml) { |options| options.noent.dtdattr }
      prefixes = File.read("#{source}.ns").split if File.exist?("#{source}.ns")
      node_set = C14NVectorTests.node_set(id) if File.exist?("#{source}.xpath")
      block = ->(object, parent) { parent.nil? || node_set.call(Item.new(object, parent)) } if node_set

      # The node sets make too many objects for GC.stress; C14NTests has the block under it.
      canonical = unstressed { doc.canonicalize(root::XML.const_get(mode), prefixes, with_comments, &block) }
      assert_equal File.binread(File.join(FIXTURES, result)).force_encoding("UTF-8"), canonical
    end
  end
end

module C14NTests
  XML = <<~XML
    <a xmlns="urn:d" xmlns:p="urn:p" xmlns:q="urn:q" xml:lang="en"><p:b q:z="1" y="2"><!--c--><c xmlns=""/></p:b></a>
  XML

  def doc = @doc ||= root::XML(XML)

  def test_modes
    b = doc.at_xpath("//p:b", "p" => "urn:p")
    inclusive = '<p:b xmlns="urn:d" xmlns:p="urn:p" xmlns:q="urn:q" y="2" xml:lang="en" q:z="1"><c xmlns=""></c></p:b>'
    assert_equal inclusive, b.canonicalize
    assert_equal inclusive, b.canonicalize(root::XML::XML_C14N_1_1)
    assert_equal '<p:b xmlns:p="urn:p" xmlns:q="urn:q" y="2" q:z="1"><c></c></p:b>',
      b.canonicalize(root::XML::XML_C14N_EXCLUSIVE_1_0)
    assert_equal '<p:b xmlns="urn:d" xmlns:p="urn:p" xmlns:q="urn:q" y="2" q:z="1"><!--c--><c xmlns=""></c></p:b>',
      b.canonicalize(root::XML::XML_C14N_EXCLUSIVE_1_0, ["#default"], true)
  end

  def test_the_output_is_utf_8
    latin = root::XML("<?xml version='1.0' encoding='ISO-8859-1'?><a>\xE9</a>".b)
    assert_equal "<a>é</a>", latin.canonicalize
    assert_equal Encoding::UTF_8, latin.canonicalize.encoding
  end

  def test_an_attribute_and_a_text_node
    b = doc.root.first_element_child
    assert_equal ' q:z="1"', b.attribute_with_ns("z", "urn:q").canonicalize
    assert_equal "a&amp;", root::XML("<x>a&amp;</x>").root.child.canonicalize
  end

  def test_nodes_outside_the_document
    b = doc.root.first_element_child.unlink
    assert_equal "", b.canonicalize
    assert_equal "", doc.fragment("<x/>").canonicalize
    assert_equal "", root::XML::Document.new.canonicalize
  end

  def test_built_nodes
    node = doc.create_element("n", "p:x" => "<")
    doc.root << node
    node.namespace = doc.root.namespace_definitions.find { _1.prefix == "p" }
    assert_equal '<p:n xmlns:p="urn:p" p:x="&lt;"></p:n>', node.canonicalize(root::XML::XML_C14N_EXCLUSIVE_1_0)
  end

  def test_an_html_document
    svg = root::HTML5("<p>a<br><svg xlink:href='#x'></svg>").at_css("svg")
    assert_equal '<svg:svg xmlns:svg="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" ' \
      'xlink:href="#x"></svg:svg>', svg.canonicalize(root::XML::XML_C14N_EXCLUSIVE_1_0)
  end

  def test_the_block_gets_nodes_attributes_and_namespaces_with_their_parents
    seen = []
    doc.canonicalize { |object, parent| seen << [object, parent] }
    b = doc.root.first_element_child
    assert_includes seen, [b.child, b]
    assert_includes seen, [b.attribute("y"), b]
    namespaces = seen.select { |object, parent| root::XML::Namespace === object && parent == b }
    assert_equal [nil, "p", "q"], namespaces.map { |namespace, _| namespace.prefix }.sort_by(&:to_s)
  end

  def test_the_block_chooses
    without_b = doc.canonicalize { |object, _| !object.respond_to?(:name) || object.name != "b" }
    assert_equal '<a xmlns="urn:d" xmlns:p="urn:p" xmlns:q="urn:q" xml:lang="en"> y="2" q:z="1"' \
      '<c xmlns="" xml:lang="en"></c></a>', without_b
    assert_raises(ArgumentError) { doc.canonicalize { raise ArgumentError } }
  end

  def test_the_block_can_edit_the_document
    canonical = doc.canonicalize do |object, _|
      object.first_element_child&.unlink if object.respond_to?(:name) && object.name == "a"
      true
    end
    assert_equal '<a xmlns="urn:d" xmlns:p="urn:p" xmlns:q="urn:q" xml:lang="en"></a>', canonical
  end

  def test_errors
    relative = root::XML('<a><b/><c xmlns:p="../x"/></a>')
    [relative, relative.root.first_element_child].each do |node|
      error = assert_raises(RuntimeError) { node.canonicalize }
      assert_match(/\Acanonicalization failed/, error.message)
    end
    assert_raises(RuntimeError) { doc.canonicalize(7) }
    assert_raises(RuntimeError) { doc.canonicalize(root::XML::XML_C14N_1_0, ["p"]) }
    exclusive = root::XML::XML_C14N_EXCLUSIVE_1_0
    ["p", [1], [nil]].each { |prefixes| assert_raises(TypeError) { doc.canonicalize(exclusive, prefixes) } }
    assert_raises(ArgumentError) { doc.canonicalize(exclusive, ["p\0"]) }
    assert_raises(ArgumentError) { doc.canonicalize(exclusive, [], false, nil) }
  end

  def test_compaction_in_the_block
    prefixes = Array.new(10) { "p#{_1}" }
    doc = root::XML("<a #{prefixes.map { "xmlns:#{_1}='urn:#{_1}'" }.join(" ")}><b/></a>")
    expected = doc.canonicalize(root::XML::XML_C14N_EXCLUSIVE_1_0, prefixes)
    compacted = false
    actual = doc.canonicalize(root::XML::XML_C14N_EXCLUSIVE_1_0, prefixes.map(&:dup)) do
      verify_compaction unless compacted
      compacted = true
    end
    assert_equal expected, actual
  end
end

class TestC14NVectorsNokogiri < Minitest::Test
  include C14NVectorTests

  def root = Nokogiri
end

class TestC14NVectorsLobzique < Minitest::Test
  include C14NVectorTests

  def root = Lobzique
end

class TestC14NNokogiri < Minitest::Test
  include C14NTests

  def root = Nokogiri
end

class TestC14NLobzique < Minitest::Test
  include C14NTests

  def root = Lobzique

  # Departures from libxml2 (docs/departures.md)
  def test_line_feeds_only_outside_the_document_element
    doc = Lobzique::XML("<a><?b?></a><?c?>")
    assert_equal "<?b?>", doc.root.child.canonicalize
    assert_equal "\n<?c?>", doc.root.next_sibling.canonicalize
  end

  def test_an_empty_base_is_kept
    assert_equal '<a xml:base=""></a>', Lobzique::XML('<a xml:base=""/>').canonicalize(Lobzique::XML::XML_C14N_1_1)
  end

  def test_the_block_is_asked_once_for_each_node
    seen = []
    Lobzique::XML("<a><b/></a>").canonicalize { |node, parent| seen << [node.name, parent.name] }
    assert_equal [%w[a document], %w[b a]], seen
  end

  def test_errors_say_why
    error = assert_raises(RuntimeError) { Lobzique::XML('<a xmlns="x"/>').canonicalize }
    assert_equal 'canonicalization failed: relative namespace URI "x"', error.message
  end
end

# What signature checks do: digest an element without its signature, and
# verify SignedInfo. Each variant of a signed SAML response must give the bytes
# that Nokogiri gives, so that both accept and refuse the same.
class TestC14NOfSignedDocuments < Minitest::Test
  DS = "http://www.w3.org/2000/09/xmldsig#"
  EXCLUSIVE = "http://www.w3.org/2001/10/xml-exc-c14n#"
  KEY = OpenSSL::PKey::RSA.new(2048)

  RESPONSE = <<~XML
    <samlp:Response xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" xmlns:xs="http://www.w3.org/2001/XMLSchema" ID="_r">
      <saml:Assertion xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" Version="2.0" ID="_a">
        <saml:Issuer>https://idp.example/</saml:Issuer>%s
        <saml:Subject><saml:NameID>user@example.com</saml:NameID></saml:Subject>
        <saml:AttributeValue xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:type="xs:string">a &amp; b</saml:AttributeValue>
      </saml:Assertion>
    </samlp:Response>
  XML

  SIGNED_INFO = <<~XML.chomp
    <ds:SignedInfo><ds:CanonicalizationMethod Algorithm="#{EXCLUSIVE}"/>
    <ds:Reference URI="#_a"><ds:Transforms><ds:Transform Algorithm="#{EXCLUSIVE}"><ec:InclusiveNamespaces xmlns:ec="#{EXCLUSIVE}" PrefixList="xs"/></ds:Transform></ds:Transforms>
    <ds:DigestValue>%s</ds:DigestValue></ds:Reference></ds:SignedInfo>
  XML

  # The variants that change what is signed, and those that don't
  BROKEN = {
    "text" => ->(xml) { xml.sub("user@", "admin@") },
    "white space" => ->(xml) { xml.sub("<saml:Subject>", "<saml:Subject> ") },
    "a used namespace" => ->(xml) { xml.sub("XMLSchema\" ID", "Other\" ID") },
    "a wrapped assertion" => lambda do |xml|
      original = xml[%r{<saml:Assertion.*</saml:Assertion>}m]
      xml.sub(original) { original.sub("user@", "admin@").sub("</ds:Signature>") { "<ds:Object>#{original}</ds:Object></ds:Signature>" } }
    end
  }.freeze
  EQUIVALENT = {
    "as it was signed" => ->(xml) { xml },
    "a comment" => ->(xml) { xml.sub("user@", "user<!-- -->@") },
    "attribute order and quotes" => ->(xml) { xml.sub('Version="2.0" ID="_a"', "ID='_a'  Version='2.0'") },
    "a namespace declared again" => ->(xml) { xml.sub("<saml:Subject", '<saml:Subject xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion"') },
    "an unused namespace" => ->(xml) { xml.sub("<samlp:Response", '<samlp:Response xmlns:u="urn:u" xmlns="urn:d"') },
    "character references" => ->(xml) { xml.sub("user@", "&#117;ser&#x40;").sub("a &amp; b", "<![CDATA[a & b]]>") }
  }.freeze

  def self.sign
    assertion = Nokogiri::XML(format(RESPONSE, "")).at_xpath("//*[@ID='_a']")
    digest = OpenSSL::Digest::SHA256.base64digest(assertion.canonicalize(1, ["xs"]))
    signature = "<ds:Signature xmlns:ds=\"#{DS}\">#{format(SIGNED_INFO, digest)}</ds:Signature>"
    signed_info = Nokogiri::XML(signature).root.first_element_child.canonicalize(1)
    value = [KEY.sign("SHA256", signed_info)].pack("m0")
    format(RESPONSE, signature.sub("</ds:Signature>", "<ds:SignatureValue>#{value}</ds:SignatureValue></ds:Signature>"))
  end

  SIGNED = sign

  {true => EQUIVALENT, false => BROKEN}.each do |is_valid, variants|
    variants.each do |name, change|
      define_method(:"test_#{name}") do
        xml = change.call(SIGNED)
        refute_equal SIGNED, xml unless name == "as it was signed"
        nokogiri, lobzique = unstressed { [Nokogiri, Lobzique].map { check(_1, xml) } }
        assert_equal nokogiri, lobzique
        assert_equal is_valid, lobzique.last
      end
    end
  end

  private

  def check(root, xml)
    document = root::XML(xml)
    namespaces = {"ds" => DS}
    assertion = document.at_xpath("//*[@ID='_a']")
    signature = assertion.at_xpath("./ds:Signature", namespaces)
    signed_info = signature.at_xpath("./ds:SignedInfo", namespaces)
    prefixes = signed_info.at_xpath(".//@PrefixList").value.split
    value, digest = %w[SignatureValue DigestValue].map { signature.at_xpath(".//ds:#{_1}", namespaces).text }
    canonical_info = signed_info.canonicalize(root::XML::XML_C14N_EXCLUSIVE_1_0)
    signature.unlink
    canonical = assertion.canonicalize(root::XML::XML_C14N_EXCLUSIVE_1_0, prefixes)
    is_valid = OpenSSL::Digest::SHA256.base64digest(canonical) == digest &&
      KEY.verify("SHA256", value.unpack1("m"), canonical_info)
    [canonical_info, canonical, is_valid]
  end
end
