# frozen_string_literal: true

require_relative "../test_helper"
require "nokogiri"
require "tmpdir"

module SchemaTests
  XSD = <<~XSD
    <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
      <xs:element name="r">
        <xs:complexType>
          <xs:sequence>
            <xs:element name="a" type="xs:int"/>
            <xs:element name="b" minOccurs="0"/>
          </xs:sequence>
          <xs:attribute name="n" type="xs:int" use="required"/>
        </xs:complexType>
      </xs:element>
    </xs:schema>
  XSD

  def test_an_error_is_about_its_element
    {
      '<r n="x"><a>1</a></r>' => "/r", "<r><a>1</a></r>" => "/r", '<r n="1"/>' => "/r",
      '<r n="1"><b/></r>' => "/r/b", '<r n="1"><a>z</a></r>' => "/r/a", '<r n="1" m="2"><a>1</a></r>' => "/r",
      '<r n="1">t<a>1</a></r>' => "/r", '<r n="1"><a>1</a><c/><c/></r>' => "/r/c[1]", "<q/>" => "/q"
    }.each do |xml, path|
      errors = schema.validate(root::XML(xml))
      assert_equal [path], errors.map(&:path), xml
      assert_instance_of root::XML::SyntaxError, errors.first
      assert_predicate errors.first, :error?
      assert_equal 17, errors.first.domain
      assert_match(/ERROR: Element '#{path[/\w+(?=(\[1\])?\z)/]}'/, errors.first.message)
    end
  end

  def test_errors_have_lines
    xml = %(<!-- -->\n<r\n n="x"><a\n>z</a>\n<c/></r>)
    errors = schema.validate(root::XML(xml))
    assert_equal [3, 4, 5], errors.map(&:line)
    assert_match(/\A3:0: ERROR: /, errors.first.to_s)
    Dir.mktmpdir do |dir|
      path = File.join(dir, "r.xml")
      File.write(path, xml)
      assert_equal [[3, path], [4, path], [5, path]], schema.validate(path).map { [_1.line, _1.file] }
    end
  end

  def test_errors_of_schemas_have_lines
    error = assert_raises(root::XML::SyntaxError) { schema_of(%(\n<xs:element name="r" type="none"/>)) }
    assert_equal 2, error.line
    Dir.mktmpdir do |dir|
      File.write(File.join(dir, "part.xsd"), %(<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">\n\n<xs:element name="r" type="none"/></xs:schema>))
      path = File.join(dir, "main.xsd")
      File.write(path, %(<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:include schemaLocation="part.xsd"/></xs:schema>))
      error = assert_raises(root::XML::SyntaxError) { File.open(path) { root::XML::Schema(_1) } }
      assert_equal [3, "part.xsd"], [error.line, File.basename(error.file)]
    end
  end

  def test_a_valid_document
    doc = root::XML('<r n="1"><!--c--><a>1</a><b/></r>')
    assert_empty schema.validate(doc)
    assert schema.valid?(doc)
  end

  # What is validated is the tree, however it was made.
  def test_an_entity_that_is_not_loaded_is_not_valid
    doc = root::XML('<!DOCTYPE r SYSTEM "x"><r n="1"><a>1&e;</a></r>')
    assert_includes schema.validate(doc).map(&:code), 1818
  end

  def test_an_edited_document
    doc = root::XML('<r n="1"><a>1</a></r>')
    doc.at("a").content = "x"
    refute schema.valid?(doc)
    doc.at("a").replace("<a>2</a>")
    assert schema.valid?(doc)
    doc.root.delete("n")
    refute schema.valid?(doc)
    doc.root = root::XML('<r n="1"><a>1</a></r>').root
    assert schema.valid?(doc)
  end

  def test_a_built_document
    doc = root::XML::Builder.new { |xml| xml.r(n: 1) { xml.a "1" } }.doc
    assert schema.valid?(doc)
  end

  def test_files
    in_files("valid.xml" => '<r n="1"><a>1</a></r>', "invalid.xml" => "<r/>", "broken.xml" => '<r n="1"><a>1</a>') do
      assert_empty schema.validate("valid.xml")
      refute_empty schema.validate("invalid.xml")
      refute_empty schema.validate("broken.xml")
      assert_raises(ArgumentError) { schema.validate("missing.xml") }
    end
  end

  def test_imports_are_relative_to_the_working_directory_or_the_file
    main = <<~XSD
      <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:t="urn:t" targetNamespace="urn:m">
        <xs:import namespace="urn:t" schemaLocation="types/t.xsd"/>
        <xs:element name="r" type="t:small"/>
      </xs:schema>
    XSD
    types = <<~XSD
      <!DOCTYPE xs:schema [<!ENTITY max "9">]>
      <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:t">
        <xs:include schemaLocation="more.xsd"/>
        <xs:simpleType name="small">
          <xs:restriction base="xs:int"><xs:maxInclusive value="&max;"/></xs:restriction>
        </xs:simpleType>
      </xs:schema>
    XSD
    more = '<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"/>'
    in_files("main.xsd" => main, "types/t.xsd" => types, "types/more.xsd" => more) do |dir|
      [root::XML::Schema(main), Dir.chdir("/") { File.open("#{dir}/main.xsd") { root::XML::Schema(_1) } }].each do |schema|
        assert_empty schema.errors
        assert schema.valid?(root::XML('<r xmlns="urn:m">9</r>'))
        refute schema.valid?(root::XML('<r xmlns="urn:m">10</r>'))
      end
    end
  end

  def test_schemas_that_import_each_other
    first = <<~XSD
      <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:b="b" targetNamespace="a">
        <xs:import namespace="b" schemaLocation="b.xsd"/>
        <xs:element name="r" type="b:t"/>
        <xs:simpleType name="s"><xs:restriction base="xs:int"/></xs:simpleType>
      </xs:schema>
    XSD
    second = <<~XSD
      <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:a="a" targetNamespace="b">
        <xs:import namespace="a" schemaLocation="a.xsd"/>
        <xs:complexType name="t"><xs:attribute name="n" type="a:s"/></xs:complexType>
      </xs:schema>
    XSD
    in_files("a.xsd" => first, "b.xsd" => second) do
      [root::XML::Schema(first), File.open("a.xsd") { root::XML::Schema(_1) }].each do |schema|
        assert schema.valid?(root::XML('<r xmlns="a" n="1"/>'))
        refute schema.valid?(root::XML('<r xmlns="a" n="x"/>'))
      end
    end
  end

  # b.xsd reads the main schema again, as a file whose own import leads nowhere (#30).
  def test_an_import_of_the_main_schema_from_another_directory
    first = <<~XSD
      <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:b="b" targetNamespace="a">
        <xs:import namespace="b" schemaLocation="schemas/b.xsd"/>
        <xs:element name="r" type="b:t"/>
        <xs:simpleType name="s"><xs:restriction base="xs:int"/></xs:simpleType>
      </xs:schema>
    XSD
    second = <<~XSD
      <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:a="a" targetNamespace="b">
        <xs:import namespace="a" schemaLocation="a.xsd"/>
        <xs:simpleType name="t"><xs:restriction base="a:s"/></xs:simpleType>
      </xs:schema>
    XSD
    in_files("schemas/a.xsd" => first, "schemas/b.xsd" => second) do
      schema = root::XML::Schema(first)
      assert schema.valid?(root::XML('<r xmlns="a">1</r>'))
      refute schema.valid?(root::XML('<r xmlns="a">x</r>'))
    end
  end

  def test_only_the_first_import_of_a_namespace_counts
    schema = ->(content) { %(<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="b">#{content}</xs:schema>) }
    type = ->(name, base) { %(<xs:simpleType name="#{name}"><xs:restriction base="xs:#{base}"/></xs:simpleType>) }
    main = ->(second, name) do
      <<~XSD
        <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:b="b" targetNamespace="a">
          <xs:import namespace="b" schemaLocation="one.xsd"/>
          <xs:import namespace="b" schemaLocation="#{second}"/>
          <xs:element name="r" type="b:#{name}"/>
        </xs:schema>
      XSD
    end
    in_files("one.xsd" => schema[type["t", "int"]], "two.xsd" => schema[type["t", "string"] + type["u", "string"]]) do
      imported = root::XML::Schema(main["two.xsd", "t"])
      assert_equal 1, imported.errors.size
      assert imported.errors.first.warning?
      assert_match(/Skipping .*two\.xsd.*one\.xsd/, imported.errors.first.message)
      assert imported.valid?(root::XML('<r xmlns="a">1</r>'))
      refute imported.valid?(root::XML('<r xmlns="a">x</r>'))
      assert_raises(root::XML::SyntaxError) { root::XML::Schema(main["two.xsd", "u"]) }
      assert_empty root::XML::Schema(main["one.xsd", "t"]).errors
    end
  end

  # Without the second one, the declaration of y would be missing, and so anything valid.
  def test_equal_documents_with_other_neighbours
    schema = ->(content) { %(<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">#{content}</xs:schema>) }
    same = schema['<xs:include schemaLocation="types.xsd"/>']
    files = {
      "a/same.xsd" => same, "a/types.xsd" => schema['<xs:element name="x" type="xs:int"/>'],
      "b/same.xsd" => same, "b/types.xsd" => schema['<xs:element name="y" type="xs:int"/>']
    }
    in_files(files) do
      schema = schema_of('<xs:include schemaLocation="a/same.xsd"/><xs:include schemaLocation="b/same.xsd"/><xs:element name="r"><xs:complexType><xs:sequence><xs:any processContents="lax"/></xs:sequence></xs:complexType></xs:element>')
      %w[x y].each do |name|
        assert schema.valid?(root::XML("<r><#{name}>1</#{name}></r>"))
        refute schema.valid?(root::XML("<r><#{name}>z</#{name}></r>"))
      end
    end
  end

  def test_locations_relative_to_a_remote_document
    in_files("types.xsd" => XSD) do
      doc = root::XML('<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:include schemaLocation="types.xsd"/></xs:schema>', "http://127.0.0.1:1/main.xsd")
      assert_raises(root::XML::SyntaxError) { root::XML::Schema.from_document(doc) }
    end
  end

  def test_nil_without_a_declaration
    schema = schema_of('<xs:element name="r"><xs:complexType><xs:sequence><xs:any processContents="lax"/></xs:sequence></xs:complexType></xs:element>')
    assert schema.valid?(root::XML('<r><x xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:nil="true">x</x></r>'))
  end

  def test_a_missing_import_is_a_warning
    schema = schema_of('<xs:import namespace="urn:x" schemaLocation="missing.xsd"/><xs:element name="r"/>')
    assert schema.errors.any? { _1.warning? && _1.message.include?("missing.xsd") }
    assert schema.valid?(root::XML("<r/>"))
  end

  def test_schemas_that_raise
    [
      "<xs:include schemaLocation='missing.xsd'/>", "<xs:element name='r' type='xs:nope'/>",
      "<xs:element name='r' type='nope'/>", "<xs:element name='r' substitutionGroup='nope'/>", "<xs:nope/>",
      "<xs:simpleType name='l'><xs:list itemType='xs:nope'/></xs:simpleType>",
      "<xs:complexType name='t'><xs:sequence/><xs:assert test='false()'/></xs:complexType>"
    ].each { |content| assert_raises(root::XML::SyntaxError, content) { schema_of(content) } }
    ["", "<a/>"].each { |xsd| assert_raises(root::XML::SyntaxError, xsd) { root::XML::Schema(xsd) } }
  end

  # The sender of a document doesn't choose what it is valid as.
  def test_types_of_undeclared_elements
    schema = schema_of(<<~XSD)
      <xs:complexType name="abstract" abstract="true"/>
      <xs:complexType name="concrete"/>
      <xs:element name="strict"><xs:complexType><xs:sequence><xs:any/></xs:sequence></xs:complexType></xs:element>
      <xs:element name="lax"><xs:complexType><xs:sequence><xs:any processContents="lax"/></xs:sequence></xs:complexType></xs:element>
      <xs:element name="skip"><xs:complexType><xs:sequence><xs:any processContents="skip"/></xs:sequence></xs:complexType></xs:element>
    XSD
    namespaces = 'xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:xs="http://www.w3.org/2001/XMLSchema"'
    {
      "%s" => [], "<strict>%s</strict>" => [], "<lax>%s</lax>" => %w[concrete xs:string xs:anyType],
      "<lax><y>%s</y></lax>" => %w[concrete xs:string xs:anyType],
      "<skip>%s</skip>" => %w[abstract concrete xs:string xs:anyType xs:nope]
    }.each do |context, valid|
      %w[abstract concrete xs:string xs:anyType xs:nope].each do |type|
        xml = format(context, "<x #{namespaces} xsi:type='#{type}'/>")
        assert_equal valid.include?(type), schema.valid?(root::XML(xml)), xml
      end
    end
  end

  # Each schema with what is valid and what isn't, and the code of the first error.
  FEATURES = {
    "particles" => [<<~XSD, ["<r><a/><b/><a/><b/></r>", "<r><c/></r>", "<r><c/><d/></r>"], {"<r><a/></r>" => 1871, "<r><c/><a/></r>" => 1871, "<r/>" => 1871}],
      <xs:group name="g"><xs:choice><xs:sequence maxOccurs="2"><xs:element name="a"/><xs:element name="b"/></xs:sequence><xs:sequence><xs:element name="c"/><xs:element name="d" minOccurs="0"/></xs:sequence></xs:choice></xs:group>
      <xs:element name="r"><xs:complexType><xs:group ref="g"/></xs:complexType></xs:element>
    XSD
    "counts" => [<<~XSD, ["<r>#{"<a/>" * 4}</r>", "<r>#{"<a/>" * 9}</r>", "<r>#{"<a/>" * 2}<b/>#{"<a/>" * 3}</r>"], {"<r>#{"<a/>" * 3}</r>" => 1871, "<r>#{"<a/>" * 10}</r>" => 1871, "<r><a/><b/><a/><a/></r>" => 1871}],
      <xs:element name="r"><xs:complexType><xs:sequence minOccurs="2" maxOccurs="3"><xs:element name="a" minOccurs="2" maxOccurs="3"/><xs:element name="b" minOccurs="0"/></xs:sequence></xs:complexType></xs:element>
    XSD
    "all" => [<<~XSD, ["<r><b/><a/></r>", "<r><a/></r>"], {"<r><b/></r>" => 1871, "<r><a/><a/></r>" => 1871}],
      <xs:element name="r"><xs:complexType><xs:all><xs:element name="a"/><xs:element name="b" minOccurs="0"/></xs:all></xs:complexType></xs:element>
    XSD
    "derivation" => [<<~XSD, ["<r><a/><b/></r>", "<s n='2'>1</s>"], {"<r><b/></r>" => 1871, "<s>1</s>" => 1868, "<s n='2'>x</s>" => 1824, "<s n='3'>1</s>" => 1874, "<s n='2'><a/></s>" => 1842}],
      <xs:complexType name="base"><xs:sequence><xs:element name="a"/></xs:sequence></xs:complexType>
      <xs:element name="r"><xs:complexType><xs:complexContent><xs:extension base="base"><xs:sequence><xs:element name="b"/></xs:sequence></xs:extension></xs:complexContent></xs:complexType></xs:element>
      <xs:complexType name="number"><xs:simpleContent><xs:extension base="xs:int"><xs:attribute name="n" type="xs:int" fixed="2"/></xs:extension></xs:simpleContent></xs:complexType>
      <xs:element name="s"><xs:complexType><xs:simpleContent><xs:restriction base="number"><xs:attribute name="n" type="xs:int" fixed="2" use="required"/></xs:restriction></xs:simpleContent></xs:complexType></xs:element>
    XSD
    "substitution groups" => [<<~XSD, ["<r><b/></r>", "<r><c/></r>"], {"<r><a/></r>" => 1846, "<r><d/></r>" => 1871}],
      <xs:element name="a" abstract="true" type="xs:string"/>
      <xs:element name="b" substitutionGroup="a"/>
      <xs:element name="c" substitutionGroup="b"/>
      <xs:element name="d"/>
      <xs:element name="r"><xs:complexType><xs:sequence><xs:element ref="a"/></xs:sequence></xs:complexType></xs:element>
    XSD
    "simple types" => [<<~XSD, ["<r>a-1</r>", "<n>9</n>", "<l>1 2</l>", "<u>3</u>", "<u>x</u>", "<l> 1\n2 3 </l>"], {"<r>A-1</r>" => 1839, "<n>10</n>" => 1834, "<n>1.25</n>" => 1838, "<l>1</l>" => 1831, "<l>1 x</l>" => 1824, "<u>y</u>" => 1826}],
      <xs:element name="r"><xs:simpleType><xs:restriction base="xs:token"><xs:pattern value="[a-z]-\\d"/></xs:restriction></xs:simpleType></xs:element>
      <xs:element name="n"><xs:simpleType><xs:restriction base="xs:decimal"><xs:maxInclusive value="9.5"/><xs:fractionDigits value="1"/></xs:restriction></xs:simpleType></xs:element>
      <xs:simpleType name="ints"><xs:list itemType="xs:int"/></xs:simpleType>
      <xs:element name="l"><xs:simpleType><xs:restriction base="ints"><xs:minLength value="2"/></xs:restriction></xs:simpleType></xs:element>
      <xs:element name="u"><xs:simpleType><xs:union memberTypes="xs:int"><xs:simpleType><xs:restriction base="xs:string"><xs:enumeration value="x"/></xs:restriction></xs:simpleType></xs:union></xs:simpleType></xs:element>
    XSD
    "ranges" => [<<~XSD, ["<b>127</b>", "<s>9</s>"], {"<b>128</b>" => 1824, "<s>10</s>" => 1834, "<s>-129</s>" => 1824}],
      <xs:element name="b" type="xs:byte"/>
      <xs:element name="s"><xs:simpleType><xs:restriction base="xs:byte"><xs:maxInclusive value="9"/></xs:restriction></xs:simpleType></xs:element>
    XSD
    "nil, defaults and fixed values" => [<<~XSD, ["<r xsi:nil='true'/>", "<r>1</r>", "<f/>", "<f>1</f>"], {"<r xsi:nil='true'>1</r>" => 1848, "<r/>" => 1824, "<f>2</f>" => 1858, "<f xsi:nil='false'>1</f>" => 1847}],
      <xs:element name="r" type="xs:int" nillable="true"/>
      <xs:element name="f" type="xs:decimal" fixed="1"/>
    XSD
    "identity constraints" => [<<~XSD, ["<r><k i='1'/><k i='2'/><f i='01'/></r>"], {"<r><k i='1'/><k i='01'/></r>" => 1877, "<r><k/></r>" => 1877, "<r><k i='1'/><f i='2'/></r>" => 1877}],
      <xs:complexType name="t"><xs:attribute name="i" type="xs:int"/></xs:complexType>
      <xs:element name="r">
        <xs:complexType><xs:sequence><xs:element name="k" type="t" maxOccurs="9"/><xs:element name="f" type="t" minOccurs="0"/></xs:sequence></xs:complexType>
        <xs:key name="key"><xs:selector xpath="k"/><xs:field xpath="@i"/></xs:key>
        <xs:keyref name="reference" refer="key"><xs:selector xpath=".//f"/><xs:field xpath="@i"/></xs:keyref>
      </xs:element>
    XSD
    "IDs" => [<<~XSD, ["<r><a i='x'/><a i='y'/></r>"], {"<r><a i='x'/><a i='x'/></r>" => 1824}],
      <xs:element name="r"><xs:complexType><xs:sequence><xs:element name="a" maxOccurs="9"><xs:complexType><xs:attribute name="i" type="xs:ID"/></xs:complexType></xs:element></xs:sequence></xs:complexType></xs:element>
    XSD
    "empty and mixed content" => [<<~XSD, ["<e/>", "<e><!--c--></e>", "<m>a<a/>b</m>"], {"<e>x</e>" => 1841, "<e><a/></e>" => 1841, "<m>a</m>" => 1871}]
      <xs:element name="e"><xs:complexType/></xs:element>
      <xs:element name="m"><xs:complexType mixed="true"><xs:sequence><xs:element name="a"/></xs:sequence></xs:complexType></xs:element>
    XSD
  }.freeze

  FEATURES.each do |feature, (xsd, valid, invalid)|
    define_method("test_#{feature.tr(" ", "_")}") do
      schema = schema_of(xsd)
      parse = ->(xml) { root::XML(xml.sub(/(?=[ >\/])/, ' xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"')) }
      valid.each { |xml| assert_empty schema.validate(parse[xml]), xml }
      invalid.each { |xml, code| assert_equal code, schema.validate(parse[xml]).first&.code, xml }
    end
  end

  def test_redefine
    original = <<~XSD
      <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
        <xs:complexType name="t"><xs:sequence><xs:element name="a"/></xs:sequence></xs:complexType>
        <xs:element name="r" type="t"/>
      </xs:schema>
    XSD
    in_files("original.xsd" => original) do
      schema = schema_of(<<~XSD)
        <xs:redefine schemaLocation="original.xsd">
          <xs:complexType name="t"><xs:complexContent><xs:extension base="t"><xs:sequence><xs:element name="b"/></xs:sequence></xs:extension></xs:complexContent></xs:complexType>
        </xs:redefine>
      XSD
      assert schema.valid?(root::XML("<r><a/><b/></r>"))
      refute schema.valid?(root::XML("<r><a/></r>"))
    end
  end

  def test_imports_in_other_encodings
    declaration = '<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:x"><!--é--><xs:element name="n" type="xs:int"/></xs:schema>'
    lax = '<xs:import namespace="urn:x" schemaLocation="x.xsd"/><xs:element name="r"><xs:complexType><xs:sequence><xs:any processContents="lax"/></xs:sequence></xs:complexType></xs:element>'
    %w[ISO-8859-1 UTF-16 UTF-8].each do |encoding|
      in_files("x.xsd" => %(<?xml version="1.0" encoding="#{encoding}"?>#{declaration}).encode(encoding)) do
        schema = schema_of(lax)
        assert_empty schema.errors, encoding
        refute schema.valid?(root::XML('<r><n xmlns="urn:x">x</n></r>')), encoding
      end
    end
  end

  def test_schema_locations_in_documents_are_not_loaded
    lax = '<xs:element name="r"><xs:complexType><xs:sequence><xs:any processContents="lax"/></xs:sequence></xs:complexType></xs:element>'
    other = '<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:x"><xs:element name="q" type="xs:int"/></xs:schema>'
    in_files("x.xsd" => other) do
      location = 'xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:schemaLocation="urn:x x.xsd"'
      assert schema_of(lax).valid?(root::XML(%(<r #{location}><q xmlns="urn:x">x</q></r>)))
      refute schema_of(lax).valid?(root::XML(%(<q xmlns="urn:x" #{location}>1</q>)))
    end
  end

  def test_arguments
    assert_raises(TypeError) { root::XML::Schema.from_document(nil) }
    assert_raises(ArgumentError) { schema.validate("<r/>") }
    assert_raises(NoMethodError) { schema.validate_document(root::XML("<r/>")) }
    assert_raises(TypeError) { root::XML::Schema.allocate }
  end

  def test_a_node_instead_of_a_document_is_deprecated
    verbose, deprecated = $VERBOSE, Warning[:deprecated]
    $VERBOSE = Warning[:deprecated] = true
    assert_output(nil, /Passing a Node as the first parameter to Schema.from_document is deprecated/) do
      assert_instance_of root::XML::Schema, root::XML::Schema.from_document(root::XML(XSD).root)
    end
  ensure
    $VERBOSE = verbose
    Warning[:deprecated] = deprecated
  end

  private

  def schema = root::XML::Schema(XSD)

  def schema_of(content) = root::XML::Schema(%(<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">#{content}</xs:schema>))

  def in_files(files)
    Dir.mktmpdir do |dir|
      files.each do |name, content|
        FileUtils.mkdir_p(File.dirname(File.join(dir, name)))
        File.binwrite(File.join(dir, name), content)
      end
      Dir.chdir(dir) { yield dir }
    end
  end
end

class TestSchemaNokogiri < Minitest::Test
  include SchemaTests

  def root = Nokogiri
end

class TestSchemaLobzique < Minitest::Test
  include SchemaTests

  def root = Lobzique

  def test_only_so_many_errors
    xsd = XSD.sub('name="a"', 'name="a" maxOccurs="unbounded"')
    doc = Lobzique::XML("<r n='1'>#{"<a>x</a>" * 1500}</r>")
    assert_equal 1000, Lobzique::XML::Schema(xsd).validate(doc).size
  end

  # Without what it imports, a schema allows more.
  def test_an_import_that_cannot_be_read
    in_files("x.xsd" => '<?xml version="1.0" encoding="KOI8-R"?><a/>') do
      error = assert_raises(Lobzique::XML::SyntaxError) { schema_of('<xs:import namespace="urn:x" schemaLocation="x.xsd"/>') }
      assert_match(/KOI8-R/, error.message)
    end
  end

  # libxml2 takes each of them for a definition of its own.
  def test_copies_of_documents
    leaf = '<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:element name="x" type="xs:int"/></xs:schema>'
    outer = '<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:include schemaLocation="leaf.xsd"/><xs:element name="y"/></xs:schema>'
    in_files("a/leaf.xsd" => leaf, "a/outer.xsd" => outer, "b/leaf.xsd" => leaf, "b/outer.xsd" => outer) do
      schema = schema_of('<xs:include schemaLocation="a/outer.xsd"/><xs:include schemaLocation="b/outer.xsd"/>')
      assert schema.valid?(Lobzique::XML("<x>1</x>"))
    end
  end

  # libxml2 compares their text.
  def test_fixed_values_are_values
    schema = schema_of('<xs:element name="f" type="xs:decimal" fixed="1"/>')
    assert schema.valid?(Lobzique::XML("<f>1.0</f>"))
    refute schema.valid?(Lobzique::XML("<f>1.1</f>"))
  end

  # libxml2 doesn't look for the ID.
  def test_references_to_no_id
    schema = schema_of('<xs:element name="r"><xs:complexType><xs:attribute name="i" type="xs:ID"/><xs:attribute name="f" type="xs:IDREFS"/></xs:complexType></xs:element>')
    assert schema.valid?(Lobzique::XML("<r i='x' f='x x'/>"))
    refute schema.valid?(Lobzique::XML("<r i='x' f='x y'/>"))
  end

  # Nokogiri takes some of them, as libxml2 recovers.
  def test_schemas_that_are_not_well_formed
    [XSD.sub("</xs:schema>", ""), XSD.sub('use="required"', "use=required")].each do |xsd|
      assert_raises(Lobzique::XML::SyntaxError, xsd) { Lobzique::XML::Schema(xsd) }
      assert_raises(Lobzique::XML::SyntaxError, xsd) { Lobzique::XML::Schema.from_document(Lobzique::XML(xsd)) }
    end
  end

  def test_errors_of_a_file_that_is_not_well_formed
    in_files("broken.xml" => "<r>") do
      errors = schema.validate("broken.xml")
      assert_equal ["broken.xml"], errors.map(&:file).uniq
      assert errors.all? { _1.is_a?(Lobzique::XML::SyntaxError) }
      assert_predicate errors.last, :fatal?
    end
  end
end
