# frozen_string_literal: true

require "test_helper"
require "nokogiri"

# The W3C XML Conformance Test Suite, as far as it applies to XML 1.0, fifth
# edition, and Namespaces 1.0 without external entities. script/fetch_xmlconf
# gets it.
class TestConformance < Minitest::Test
  SUITE = File.expand_path("../../tmp/xmlconf", __dir__)
  MANIFESTS = %w[
    xmltest/xmltest.xml sun/sun-valid.xml sun/sun-invalid.xml sun/sun-not-wf.xml sun/sun-error.xml
    oasis/oasis.xml japanese/japanese.xml
    ibm/ibm_oasis_valid.xml ibm/ibm_oasis_invalid.xml ibm/ibm_oasis_not-wf.xml
    eduni/errata-2e/errata2e.xml eduni/errata-3e/errata3e.xml eduni/errata-4e/errata4e.xml
    eduni/namespaces/1.0/rmt-ns10.xml eduni/misc/ht-bh.xml
  ].freeze

  # ID => why the result differs
  KNOWN = {
    "ibm-valid-P29-ibm29v01.xml" => "the output has a processing instruction of the internal subset, which is no node",
    "hst-lhs-007" => "a byte order mark overrules the declaration, as in libxml2",
    "hst-lhs-008" => "a byte order mark overrules the declaration, as in libxml2"
  }.freeze

  Case = Struct.new(:id, :type, :path, :output, :external, :namespaces)

  def self.cases
    MANIFESTS.flat_map do |manifest|
      dir = File.dirname(File.join(SUITE, manifest))
      Nokogiri::XML(File.read(File.join(SUITE, manifest))).xpath("//TEST").filter_map do |test|
        next if test["RECOMMENDATION"]&.match?(/1\.1/) || test["VERSION"] == "1.1"
        next if test["EDITION"] && !test["EDITION"].split.include?("5")

        Case.new(
          id: test["ID"], type: test["TYPE"], path: File.join(dir, test["URI"]),
          output: test["OUTPUT"] && File.join(dir, test["OUTPUT"]),
          external: (test["ENTITIES"] || "none") != "none",
          namespaces: test["RECOMMENDATION"]&.start_with?("NS")
        )
      end
    end
  end

  # Not a case for GC.stress: thousands of parses with no Ruby objects of note
  def gc_stress? = false

  def test_well_formed_documents_parse
    check(%w[valid invalid]) do |test|
      errors = parse(test).errors.select(&:fatal?)
      errors.first&.message
    end
  end

  def test_canonical_output
    check(%w[valid invalid]) do |test|
      next if test.output.nil? || test.external

      expected = File.binread(test.output).force_encoding(Encoding::UTF_8)
      # The outputs with a doctype also list the notations.
      expected = expected.sub(/<!DOCTYPE [^\[]*\[\n.*?\]>\n/m, "")
      actual = canonical(parse(test))
      "expected #{expected.inspect}\n     got #{actual.inspect}" unless actual == expected
    end
  end

  def test_malformed_documents_do_not_parse
    check(%w[not-wf]) do |test|
      next if test.external

      "no error" if Lobzique::XML(File.binread(test.path), &:strict).errors.none? || !test.namespaces
    rescue Lobzique::XML::SyntaxError
      nil
    end
  end

  private

  def check(types)
    skip "run script/fetch_xmlconf" unless File.exist?(SUITE)

    tests = self.class.cases.select { types.include?(_1.type) }
    assert_operator tests.size, :>, 500
    failures = tests.filter_map do |test|
      problem = yield(test)
      "#{test.id} (#{test.path.delete_prefix(SUITE)}): #{problem}" if problem && !KNOWN.key?(test.id)
    end
    assert_empty failures, failures.join("\n")
  end

  def parse(test) = Lobzique::XML(File.binread(test.path))

  # James Clark's canonical XML (xmltest/canonxml.html)
  def canonical(node)
    case node
    when Lobzique::XML::Document then node.children.map { canonical(_1) }.join
    when Lobzique::XML::Element
      attributes = node.namespace_definitions.map { [["xmlns", _1.prefix].compact.join(":"), _1.href] } +
        node.attribute_nodes.map { [qualified(_1), _1.value] }
      attributes = attributes.sort.map { |name, value| " #{name}=\"#{escape(value)}\"" }.join
      "<#{qualified(node)}#{attributes}>#{node.children.map { canonical(_1) }.join}</#{qualified(node)}>"
    when Lobzique::XML::Text then escape(node.content)
    when Lobzique::XML::ProcessingInstruction then "<?#{node.name} #{node.content}?>"
    end
  end

  def qualified(node) = [node.namespace&.prefix, node.name].compact.join(":")

  ESCAPES = {
    "&" => "&amp;", "<" => "&lt;", ">" => "&gt;", '"' => "&quot;", "\t" => "&#9;", "\n" => "&#10;", "\r" => "&#13;"
  }.freeze

  def escape(text) = text.gsub(/[&<>"\t\n\r]/, ESCAPES)
end
