# frozen_string_literal: true

require "base64"
require "zlib"
require "tmpdir"
require_relative "harness"
require_relative "schema_generator"

module Differential
  # SAML messages and metadata, and random mutations of them: the messages of
  # ruby-saml's suite and the ones in saml/, which use the rest of the schemas.
  module SAMLCorpus
    SCHEMA_DIR = File.join(Corpus::FIXTURES, "ruby-saml", "schemas")
    SCHEMAS = {
      "protocol" => "saml-schema-protocol-2.0.xsd",
      "metadata" => "saml-schema-metadata-2.0.xsd",
      "metadata-ui" => "sstc-saml-metadata-ui-v1.0.xsd",
      "authn-context" => "saml-schema-authn-context-2.0.xsd"
    }.freeze

    NAMESPACES = {
      "saml" => "urn:oasis:names:tc:SAML:2.0:assertion", "samlp" => "urn:oasis:names:tc:SAML:2.0:protocol",
      "md" => "urn:oasis:names:tc:SAML:2.0:metadata", "ds" => "http://www.w3.org/2000/09/xmldsig#",
      "xenc" => "http://www.w3.org/2001/04/xmlenc#", "xs" => "http://www.w3.org/2001/XMLSchema",
      "xsi" => "http://www.w3.org/2001/XMLSchema-instance"
    }.freeze

    TYPES = %w[
      saml:SubjectConfirmationDataType saml:KeyInfoConfirmationDataType saml:AssertionType saml:AuthnStatementType
      saml:StatementAbstractType saml:NameIDType saml:AudienceRestrictionType saml:OneTimeUseType
      saml:ConditionAbstractType saml:AttributeType samlp:ResponseType samlp:AuthnRequestType
      samlp:StatusResponseType samlp:RequestAbstractType md:EndpointType md:IndexedEndpointType
      xenc:EncryptedDataType ds:KeyInfoType xs:string xs:integer xs:int xs:boolean xs:anyType xs:dateTime
      xs:base64Binary xs:date xs:decimal xs:anyURI xs:NCName xs:double xs:anySimpleType xs:nope nope:foo foo
    ].freeze

    VALUES = [
      "", " ", "x", "0", "-1", "1", "01", "+5", "1.5", "true", "false", "TRUE", "2.0", "2024-01-01T00:00:00Z",
      " 2024-01-01T00:00:00Z ", "2024-02-30T00:00:00Z", "2024-13-01T00:00:00Z", "2024-01-01T24:00:00Z",
      "2024-01-01T25:00:00Z", "2024-01-01T00:00:00", "2024-01-01T00:00:00.123456789+14:00",
      "2024-01-01T00:00:00+14:01", "0000-01-01T00:00:00Z", "-0001-01-01T00:00:00Z", "12024-01-01T00:00:00Z",
      "2024-01-01", "9" * 29, "_id", "1id", "a:b", "a b", "a\tb", "a\nb", "http://x/ y", "http://x/%zz", "%", "[",
      "\\", "^", "http://é/", "urn:a:b", "a#b#c", "YWJj", "YWJ", "YW Jj", " YWJj\n", "YWI=", "YQ==", "YR==",
      "YWJj=", "====", "exact", "minimum", "Permit", "permit", " Permit", "65535", "65536", "-32768", "INF", "1e5",
      "en", "en-US", "e_n", "encryption", "signing", "PT1H", "P1D", "P", NAMESPACES["samlp"], "x" * 1100, "é",
      "a.b-c", "-a", "\u00a0", "１"
    ].freeze

    CONTENT = ["text", "<!--c-->", "<?pi x?>", "<![CDATA[ ]]>", "<![CDATA[x]]>", "<none/>", "<e:x xmlns:e='urn:e'/>"].freeze

    module_function

    # Each message, and `rounds` mutations of it. `context` has the schema.
    def each(rounds:, seed:)
      return enum_for(:each, rounds: rounds, seed: seed) unless block_given?

      messages = documents
      pool = messages.values.flat_map { |doc| doc.xpath("//*").to_a }
        .group_by { |node| [node.namespace&.href, node.name] }.values.flat_map { _1.first(6) }
      messages.each_with_index do |(id, doc), index|
        random = Random.new(seed + index)
        [doc, *Array.new(rounds) { mutated(doc, pool, random) }].each_with_index do |message, round|
          input = message.to_xml(save_with: 0)
          names = round.zero? ? SCHEMAS.keys : schemas_for(message)
          names.each do |name|
            yield Case.new(id: "#{id}##{round} (#{name})", source: "saml", kind: :document, input: input, context: name)
          end
        end
      end
    end

    def documents
      paths = Dir[File.join(Corpus::FIXTURES, "ruby-saml/{responses,logout_requests,metadata}/**/*")].select { File.file?(_1) }
      (paths + Dir[File.join(__dir__, "saml", "*.xml")]).sort.each_with_object({}) do |path, found|
        doc = parse(decoded(File.binread(path)))
        found[path.delete_prefix("#{Corpus::ROOT}/test/")] = doc if doc&.root && !doc.internal_subset
      end
    end

    def decoded(message)
      message = Base64.decode64(message) unless message.include?("<")
      message.include?("<") ? message : Zlib::Inflate.new(-Zlib::MAX_WBITS).inflate(message)
    end

    def parse(input)
      Nokogiri::XML(input, &:strict)
    rescue Nokogiri::XML::SyntaxError
      nil
    end

    def schemas_for(doc)
      case doc.root&.namespace&.href
      when /:metadata/ then %w[metadata metadata-ui]
      when /:ac\b/ then %w[authn-context]
      else %w[protocol]
      end
    end

    # One or two edits. Some can't be made where they land.
    def mutated(doc, pool, random)
      copy = doc.dup
      random.rand(1..2).times do
        mutate(copy, pool, random)
      rescue ArgumentError, RuntimeError, Nokogiri::XML::SyntaxError
        next
      end
      copy.root ? copy : doc
    end

    def mutate(doc, pool, random)
      pick = ->(list) { list.sample(random: random) }
      node = pick[doc.xpath("//*").to_a]
      is_root = node == doc.root
      case random.rand(20)
      when 0 then is_root ? node.children.unlink : node.unlink
      when 1 then node.add_next_sibling(node.dup) unless is_root
      when 2 then node.next_element&.add_next_sibling(node)
      when 3 then pick[node.attribute_nodes]&.unlink
      when 4, 5 then pick[node.attribute_nodes]&.value = pick[VALUES]
      when 6, 7 then pick[node.xpath("descendant-or-self::*[not(*)]").to_a].content = pick[VALUES]
      when 8 then node["extra"] = "1"
      when 9
        node.add_namespace_definition("ext", "urn:ext")
        node["ext:extra"] = "1"
      when 10
        NAMESPACES.each { |prefix, href| node.add_namespace_definition(prefix, href) }
        node["xsi:type"] = pick[TYPES]
      when 11
        node.add_namespace_definition("xsi", NAMESPACES["xsi"])
        node["xsi:nil"] = pick[%w[true false 1 0 maybe]]
        node.children.unlink if random.rand(2).zero?
      when 12, 13, 14 then node.add_child(pick[pool].dup)
      when 15 then (node.first_element_child || node).then { |at| (at == node) ? at.add_child("x") : at.add_previous_sibling(pick[pool].dup) }
      when 16 then node.name = pick[%w[Foo Assertion Issuer Subject Attribute]]
      when 17 then node.add_child(pick[CONTENT])
      when 18
        # Signature wrapping
        unless is_root
          wrapped = node.dup
          node.replace(pick[pool].dup).then { |wrapper| wrapper.add_child(wrapped) }
        end
      else node.replace(pick[pool].dup) unless is_root
      end
    end
  end

  # Documents for random schemas, which use what the SAML ones don't
  module GeneratedSchemas
    DOCUMENTS = 8

    module_function

    # `context` has the files of the schema.
    def each(count:, seed:)
      return enum_for(:each, count: count, seed: seed) unless block_given?

      count.times do |index|
        generator = SchemaGenerator.new(seed + index)
        files = generator.files
        generator.documents(DOCUMENTS).each_with_index do |document, number|
          yield Case.new(id: "schema #{seed + index}##{number}", source: "generated", kind: :document, input: document, context: files)
        end
      end
    end
  end

  # The schema mode (docs/xml.md): whether the schema can be used, and the verdict
  # of XML::Schema#validate on each document. For a difference, `match` in known.yml
  # is for the errors of the side that rejects the document or the schema, all of them,
  # after the name of that side.
  class SchemaHarness < Harness
    MODE = "schema"

    def observe(root, kase)
      doc = root::XML(kase.input, &:strict)
      # libxml2 takes white space in a CDATA section for text that isn't
      # white space (docs/departures.md). As text it doesn't.
      doc.xpath("//text()").each { |node| node.replace(doc.create_text_node(node.content)) if node.cdata? && node.blank? }
      schema = schema(root, kase.context)
      return {verdict: "no schema", errors: Errors.new(schema)} if schema.is_a?(Array)

      errors = schema.validate(doc).map(&:message)
      # A key without the field that libxml2 failed to evaluate
      errors = errors.grep_v(/Not all fields of key/) if errors.grep(/No precomputed value/).any?
      {verdict: errors.empty? ? "valid" : "invalid", errors: Errors.new(errors)}
    end

    # Messages differ, so they are equal to any others.
    Errors = Struct.new(:messages) do
      def ==(other) = other.is_a?(Errors)
    end

    def explain(result)
      kase = result.kase
      input = kase.context.is_a?(Hash) ? [*kase.context.map { |file| file.join(": ") }, kase.input] : []
      ["FAIL #{kase.id}", *input] + [["Nokogiri", result.expected], ["lobzique", result.actual]].map do |name, seen|
        "#{name}: #{[seen[:verdict], *seen[:errors].messages.first(3)].join("\n    ")}"
      end
    end

    private

    def find_known(_kase, expected, actual)
      return if expected == actual

      sides = {"Nokogiri" => expected, "lobzique" => actual}
      strictest = VERDICTS & sides.values.map { |seen| seen[:verdict] }
      messages = sides.select { |_, seen| seen[:verdict] == strictest.first }.flat_map do |name, seen|
        seen[:errors].messages.map { |message| "#{name}: #{message}" }
      end
      entries = messages.map { |message| @known.find { |known| known[:pattern].match?(message) } }
      entries.first if entries.all?
    end

    VERDICTS = ["no schema", "invalid", "valid"].freeze

    # The errors of one that can't be used
    def schema(root, name)
      return generated(root, name) if name.is_a?(Hash)

      @schemas ||= {}
      @schemas[[root, name]] ||= File.open(File.join(SAMLCorpus::SCHEMA_DIR, SAMLCorpus::SCHEMAS.fetch(name))) do |file|
        root::XML::Schema(file)
      end
    end

    def generated(root, files)
      @generated ||= {}
      files_before, schema = @generated[root]
      return schema if files_before.equal?(files)

      schema = Dir.mktmpdir do |directory|
        files.each { |name, text| File.write(File.join(directory, name), text) }
        File.open(File.join(directory, "main.xsd")) { |file| root::XML::Schema(file) }
      rescue root::XML::SyntaxError => e
        # The errors that libxml2 repeats less specifically are left out.
        e.message.lines(chomp: true).grep(/ERROR/).grep_v(/does not validate against the base type/).map { |line| "schema: #{line}" }
      end
      @generated[root] = [files, schema]
      schema
    end
  end
end
