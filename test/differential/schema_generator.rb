# frozen_string_literal: true

module Differential
  # A random schema, in up to three files, and documents that are mostly valid. It needs
  # only the standard library, so that script/schema_seeds runs without the gems.
  class SchemaGenerator
    XSD = "http://www.w3.org/2001/XMLSchema"
    XSI = "http://www.w3.org/2001/XMLSchema-instance"
    TARGET = "urn:t"
    OTHER = "urn:b"

    # Valid values, then others
    BUILT_IN = {
      "string" => [["", "x", "a b", " a  b ", "é", "abc", "0"], []],
      "normalizedString" => [["", "x", " a  b "], []],
      "token" => [["x", "a b", " a  b "], []],
      "boolean" => [%w[true false 1 0], ["TRUE", "", "2"]],
      "decimal" => [["0", "-1.50", "+1.5", "1.", ".5", "100", " 7 "], ["", ".", "1e1", "1,0", "x"]],
      "integer" => [["0", "-1", "007", "+5", "99999999999999999999", " 3 "], ["1.0", "", "x"]],
      "int" => [%w[0 -1 007 +5 2147483647], ["2147483648", "1.0", ""]],
      "unsignedByte" => [%w[0 1 255], %w[256 -1]],
      "positiveInteger" => [%w[1 2 10], %w[0 -1]],
      "double" => [%w[0 -0 1e3 1.0 INF -INF NaN], ["+INF", "inf", ""]],
      "float" => [%w[0 1.5 1E-2 NaN], ["x", "1e"]],
      "date" => [%w[2024-01-31 2024-02-29Z 2024-01-01+01:00], %w[2023-02-29 2024-1-1 20240101]],
      "dateTime" => [%w[2024-01-01T00:00:00 2024-01-01T01:00:00+01:00 2024-01-01T00:00:00Z 2024-01-01T24:00:00Z],
        %w[2024-01-01 2024-01-01T24:00:01Z 2024-01-01T00:00Z]],
      "time" => [%w[00:00:00 23:59:59.5Z], %w[24:01:00 1:00:00]],
      "gYear" => [%w[2024 1999Z], %w[24 02024]],
      "gMonthDay" => [%w[--02-29 --12-31], %w[--02-30 12-31]],
      "duration" => [%w[P1D PT24H P1Y2M -P1D PT0.5S], %w[P 1D P1H PT]],
      "hexBinary" => [["", "0a", "FF00"], %w[0 0g]],
      "base64Binary" => [["", "YWJj", "YW Jj", "YQ=="], %w[YWJ YQ=]],
      "NCName" => [%w[a _b a.b-c], ["1a", "a:b", "", "a b"]],
      "NMTOKEN" => [%w[a 1a a:b], ["", "a b"]],
      "NMTOKENS" => [["a", "a b", " a  1 "], [""]],
      "language" => [%w[en en-US x-a], %w[e_n toolonglanguage]],
      "ID" => [%w[i1 i2 i3 i4 i5 i6], %w[1]],
      "QName" => [%w[a t:a], %w[nope:a :a]]
    }.freeze

    NUMERIC = %w[decimal integer int unsignedByte positiveInteger].freeze
    TEXTUAL = %w[string normalizedString token NCName NMTOKEN].freeze
    PATTERNS = ["[a-z]*", "\\d+", "a|b|x", "[^ ]+", "\\w{1,3}", "(ab?c)*", "\\i\\c*", "[a-z-[aeiou]]+", ".", "-?\\d(\\.\\d+)?"].freeze

    # `values` are valid ones and others, about: the facets can say otherwise.
    Simple = Data.define(:name, :body, :base, :values, :final)
    Complex = Data.define(:name, :content, :attributes, :parent, :derivation, :abstract, :mixed, :text)
    Element = Data.define(:name, :namespace, :type, :min, :max, :nillable, :default, :members)
    Group = Data.define(:kind, :items, :min, :max)
    Wildcard = Data.define(:namespace, :process, :min, :max)
    Attribute = Data.define(:name, :namespace, :type, :use, :default)
    Node = Struct.new(:name, :attributes, :children) do
      def copy = Node.new(name, attributes.dup, children.map { _1.is_a?(Node) ? _1.copy : _1 })

      def nodes = [self, *children.grep(Node).flat_map(&:nodes)]

      def to_xml(root: false)
        given = root ? NAMESPACES.merge(attributes) : attributes
        written = given.map { |key, value| " #{key}=\"#{SchemaGenerator.escape(value)}\"" }.join
        return "<#{name}#{written}/>" if children.empty?

        "<#{name}#{written}>#{children.map { _1.is_a?(Node) ? _1.to_xml : _1 }.join}</#{name}>"
      end
    end

    NAMESPACES = {"xmlns:t" => TARGET, "xmlns:b" => OTHER, "xmlns:xs" => XSD, "xmlns:xsi" => XSI}.freeze

    def self.escape(text) = text.gsub("&", "&amp;").gsub("<", "&lt;").gsub('"', "&quot;")

    attr_reader :files

    def initialize(seed)
      @random = Random.new(seed)
      @counter = 0
      @qualified = chance(2)
      @simples = []
      @complexes = []
      @globals = []
      @definitions = []
      @imported = []
      generate
    end

    def main = @files.fetch("main.xsd")

    # `count` documents, each second one with mutations
    def documents(count)
      Array.new(count) do |index|
        @depth = @elements = 0
        root = instance(pick(@globals.reject { |element| element.name.start_with?("hidden") }))
        (index % 2).times { rand(1..2).times { mutate(root) } }
        root.to_xml(root: true)
      end
    end

    private

    def rand(range) = @random.rand(range)

    def chance(one_in) = rand(one_in).zero?

    def pick(list) = list.empty? ? nil : list[rand(list.length)]

    def fresh(prefix) = "#{prefix}#{@counter += 1}"

    def tag(name, attributes = {}, *content)
      written = attributes.compact.map { |key, value| " #{key}=\"#{self.class.escape(value.to_s)}\"" }.join
      content = content.flatten.compact
      content.empty? ? "<xs:#{name}#{written}/>" : "<xs:#{name}#{written}>#{content.join}</xs:#{name}>"
    end

    def generate
      rand(1..3).times { @simples << define(simple(fresh("s"))) }
      import if chance(3)
      rand(2..4).times { @complexes << define(complex(fresh("c"))) }
      rand(1..2).times { @globals << define_element }
      @globals << substitutions if chance(3)
      @globals << identity if chance(3)
      split
    end

    def define(type)
      @definitions << [type.name, type.is_a?(Simple) ? type.body : write_complex(type)]
      type
    end

    def simple(name)
      # libxml2 takes almost any text for base64Binary.
      base = pick(BUILT_IN.keys - ["base64Binary"])
      named = {"name" => name}
      case rand(8)
      when 0
        base = "NMTOKEN" if %w[NMTOKENS ID].include?(base)
        item = pick(BUILT_IN[base][0])
        values = [["", item, "#{item} #{item}", "a b c"], ["#{item} ,"]]
        list = tag("list", {"itemType" => "xs:#{base}"})
        if chance(2)
          facet = tag(pick(%w[length minLength maxLength]), {"value" => rand(0..3)})
          list = tag("restriction", {}, tag("simpleType", {}, list), facet)
        end
        Simple.new(name, tag("simpleType", named, list), nil, values, nil)
      when 1
        others = Array.new(2) { pick(BUILT_IN.keys - %w[ID NMTOKENS QName base64Binary]) }
        values = [0, 1].map { |side| others.flat_map { |other| BUILT_IN[other][side] } }
        body = tag("union", {"memberTypes" => others.map { "xs:#{_1}" }.join(" ")})
        Simple.new(name, tag("simpleType", named, body), nil, values, nil)
      else
        parent = @simples.select(&:base).then { |found| pick(found) if chance(3) }
        base = parent.base if parent
        values = BUILT_IN[base]
        final = "restriction" if chance(12)
        body = tag("restriction", {"base" => parent ? "t:#{parent.name}" : "xs:#{base}"}, facets(base, values[0]))
        Simple.new(name, tag("simpleType", named.merge("final" => final), body), base, values, final)
      end
    end

    def facets(base, valid)
      case rand(4)
      when 0
        return if base == "boolean"

        valid.sample(rand(1..3), random: @random).map { |value| tag("enumeration", {"value" => value}) }
      when 1 then Array.new(rand(1..2)) { tag("pattern", {"value" => pick(PATTERNS)}) }
      else
        if NUMERIC.include?(base)
          low = rand(1..4)
          [tag(pick(%w[minInclusive minExclusive]), {"value" => low}),
            (tag(pick(%w[maxInclusive maxExclusive]), {"value" => low + rand(2..200)}) if chance(2)),
            (tag("totalDigits", {"value" => rand(1..3)}) if chance(3)),
            (tag("fractionDigits", {"value" => rand(0..1)}) if base == "decimal" && chance(3))]
        elsif TEXTUAL.include?(base) || base.end_with?("Binary")
          low = rand(0..2)
          [tag("minLength", {"value" => low}), (tag("maxLength", {"value" => low + rand(0..3)}) if chance(2))]
        else
          values = valid.sort_by(&:length)
          tag(pick(%w[minInclusive maxInclusive minExclusive]), {"value" => values[0]}) if %w[date dateTime duration double time].include?(base)
        end
      end
    end

    def complex(name)
      parent = pick(@complexes) if chance(3)
      attributes = Array.new(rand(0..2)) { attribute }
      abstract = chance(10)
      if parent.nil?
        text = pick(@simples) || "xs:string" if chance(5)
        content = particle(0) unless text || chance(8)
        return Complex.new(name, content, attributes, nil, nil, abstract, !text && chance(5), text)
      end
      if parent.text || !chance(3) || parent.content.nil?
        # Nothing goes after an `all`.
        content = particle(1) unless parent.text || all?(parent)
        Complex.new(name, content, attributes, parent, "extension", abstract, parent.mixed, parent.text)
      else
        Complex.new(name, narrowed(parent.content), [], parent, "restriction", abstract, parent.mixed, nil)
      end
    end

    def all?(type) = type && ((type.content.is_a?(Group) && type.content.kind == "all") || all?(type.parent))

    # What a restriction allows
    def narrowed(group)
      return group if group.kind == "choice" || [group.min, group.max] != [1, 1]

      items = group.items.filter_map do |item|
        next if item.min.zero? && chance(3)

        item.with(min: (chance(3) && item.max == 1) ? 1 : item.min, max: chance(3) ? [item.min, 1].max : item.max)
      end
      items.empty? ? group : group.with(items: items)
    end

    def particle(depth)
      kind = (depth.zero? && chance(6)) ? "all" : pick(%w[sequence sequence choice])
      items = Array.new(rand(1..4)) do
        if kind != "all" && depth < 2 && chance(5)
          particle(depth + 1)
        elsif kind != "all" && chance(12)
          Wildcard.new(pick(["##other", "##other", OTHER, "##any", "##local"]), pick(%w[strict lax skip]), rand(0..1), 1)
        else
          min, max = (kind == "all") ? [rand(0..1), 1] : occurs
          element(min, max)
        end
      end
      # Repeated, one that can be empty is ambiguous.
      min, max = (chance(4) && kind != "all" && items.any? { _1.min != 0 }) ? occurs : [1, 1]
      Group.new(kind, items, min, max)
    end

    def occurs = pick([[1, 1], [1, 1], [0, 1], [0, "unbounded"], [1, "unbounded"], [2, 3], [0, 2], [1, 4]])

    def element(min, max)
      return pick(@globals).with(min: min, max: max) if chance(6) && @globals.any?
      return pick(@imported).with(min: min, max: max) if chance(6) && @imported.any?

      type = chance(3) ? (pick(@complexes) || some_simple) : some_simple
      default = value_constraint(type) if chance(10)
      Element.new(fresh("e"), nil, type, min, max, chance(5), default, [])
    end

    def some_simple = chance(2) ? (pick(@simples) || "xs:string") : "xs:#{pick(BUILT_IN.keys - %w[QName])}"

    def value_constraint(type)
      return if type.is_a?(Complex) || type == "xs:ID" || (type.is_a?(Simple) && type.base == "ID")

      [pick(%w[default fixed]), valid_value(type)]
    end

    def attribute
      type = some_simple
      use = pick([nil, nil, "optional", "required", "prohibited"])
      default = value_constraint(type) if use.nil? && chance(3)
      Attribute.new(fresh("a"), nil, type, use, default)
    end

    def define_element
      type = chance(5) ? some_simple : pick(@complexes)
      element = Element.new(fresh("g"), TARGET, type, 1, 1, chance(4), nil, [])
      @definitions << [element.name, write_element(element)]
      element
    end

    def substitutions
      type = pick(@complexes)
      derived = [type, *@complexes.select { |other| other.parent == type }]
      head = Element.new(fresh("h"), TARGET, type, 1, 1, false, nil, [])
      members = Array.new(rand(1..2)) { Element.new(fresh("m"), TARGET, pick(derived), 1, 1, false, nil, []) }
      extra = {"abstract" => ("true" if chance(3)), "block" => (pick(%w[substitution extension restriction #all]) if chance(5))}
      @definitions << [head.name, write_element(head, extra)]
      members.each { |member| @definitions << [member.name, write_element(member, {"substitutionGroup" => "t:#{head.name}"})] }
      list = Complex.new(fresh("c"), Group.new("sequence", [head.with(min: 0, max: "unbounded", members: members)], 1, 1), [], nil, nil, false, false, nil)
      @complexes << define(list)
      element = Element.new(fresh("g"), TARGET, list, 1, 1, false, nil, [])
      @definitions << [element.name, write_element(element)]
      element
    end

    def identity
      type = "xs:#{pick(%w[string integer decimal NMTOKEN boolean date])}"
      key = Attribute.new("k", nil, type, pick([nil, "required"]), nil)
      reference = Attribute.new("r", nil, type, nil, nil)
      child = Element.new("v", nil, chance(2) ? type : some_simple, rand(0..1), 1, chance(3), nil, [])
      item = Complex.new(fresh("c"), Group.new("sequence", [child], 1, 1), [key, reference], nil, nil, false, false, nil)
      @complexes << define(item)
      items = Group.new(pick(%w[sequence choice]), [Element.new("i", nil, item, 0, "unbounded", false, nil, []),
        Element.new("j", nil, item, 0, "unbounded", false, nil, [])], 1, 1)
      list = Complex.new(fresh("c"), items, [], nil, nil, false, false, nil)
      @complexes << define(list)
      element = Element.new(fresh("g"), TARGET, list, 1, 1, false, nil, [])
      i, j, v = %w[i j v].map { |name| @qualified ? "t:#{name}" : name }
      selector = pick([i, "#{i}|#{j}", "*", ".//#{i}", "./#{i}"])
      fields = pick([["@k"], ["@k"], [v], ["@k", v], ["#{v}|@k"]])
      constraint = tag(pick(%w[key unique]), {"name" => fresh("k")}, tag("selector", {"xpath" => selector}),
        fields.map { |field| tag("field", {"xpath" => field}) })
      if fields.length == 1 && chance(2)
        name = constraint[/name="(\w+)"/, 1]
        constraint += tag("keyref", {"name" => fresh("k"), "refer" => "t:#{name}"},
          tag("selector", {"xpath" => pick([i, j, "*"])}), tag("field", {"xpath" => "@r"}))
      end
      @definitions << [element.name, write_element(element, {}, constraint)]
      element
    end

    # Definitions of another namespace, which refer to built-in types only
    def import
      type = simple("x")
      type = simple("x") until type.body.scan("t:s").empty?
      @other = [type.body]
      rand(1..2).times do
        built_in = "xs:#{pick(BUILT_IN.keys)}"
        element = Element.new(fresh("b"), OTHER, built_in, 1, 1, false, nil, [])
        @other << tag("element", {"name" => element.name, "type" => built_in})
        @imported << element
      end
    end

    def type_name(type) = type.is_a?(String) ? type : "t:#{type.name}"

    def write_element(element, extra = {}, *content)
      occurs = {"minOccurs" => (element.min unless element.min == 1), "maxOccurs" => (element.max unless element.max == 1)}
      if element.namespace && extra.empty? && content.empty? && @definitions.any? { _1[0] == element.name }
        return tag("element", {"ref" => "t:#{element.name}", **occurs})
      end
      return tag("element", {"ref" => "b:#{element.name}", **occurs}) if element.namespace == OTHER

      tag("element", {"name" => element.name, "type" => type_name(element.type), **occurs,
        "nillable" => ("true" if element.nillable), **[element.default].compact.to_h, **extra}, *content)
    end

    def write_particle(particle)
      case particle
      when Element then write_element(particle)
      when Wildcard
        tag("any", {"namespace" => particle.namespace, "processContents" => particle.process, "minOccurs" => particle.min})
      else
        occurs = {"minOccurs" => (particle.min unless particle.min == 1), "maxOccurs" => (particle.max unless particle.max == 1)}
        tag(particle.kind, occurs, particle.items.map { write_particle(_1) })
      end
    end

    def write_complex(type)
      attributes = type.attributes.map do |attribute|
        tag("attribute", {"name" => attribute.name, "type" => type_name(attribute.type), "use" => attribute.use,
          **[attribute.default].compact.to_h})
      end
      attributes << tag("anyAttribute", {"namespace" => pick(["##any", "##other", "##local"]), "processContents" => pick(%w[lax skip strict])}) if chance(12)
      content = write_particle(type.content) if type.content
      if type.parent
        inner = tag(type.derivation, {"base" => type_name(type.parent)}, content, attributes)
        content, attributes = tag(type.text ? "simpleContent" : "complexContent", {"mixed" => ("true" if type.mixed)}, inner), []
      elsif type.text
        content, attributes = tag("simpleContent", {}, tag("extension", {"base" => type_name(type.text)}, attributes)), []
      end
      tag("complexType", {"name" => type.name, "abstract" => ("true" if type.abstract),
        "mixed" => ("true" if type.mixed && !type.parent),
        "block" => (pick(%w[extension restriction #all]) if chance(15))}, content, attributes)
    end

    # Puts some definitions in a file that is included or redefined.
    def split
      form = {"elementFormDefault" => ("qualified" if @qualified)}
      own = @definitions.map(&:last)
      directives = []
      @files = {}
      if @other
        @files["b.xsd"] = schema(OTHER, {}, @other)
        directives << tag("import", {"namespace" => OTHER, "schemaLocation" => "b.xsd"})
      end
      if chance(2)
        moved = own.shift(rand(1..own.length))
        # Without a target namespace of its own it takes that of the main file, but a
        # reference in it needs the prefix.
        target = TARGET unless chance(3)
        @files["a.xsd"] = schema(target, form, [*(directives if @other), *moved])
        directives << (redefinition || tag("include", {"schemaLocation" => "a.xsd"}))
      end
      @files["main.xsd"] = schema(TARGET, form, directives + own)
    end

    def redefinition
      type = @simples.first
      return unless chance(3) && type.base && !type.final

      facet = tag("pattern", {"value" => pick(PATTERNS)})
      tag("redefine", {"schemaLocation" => "a.xsd"},
        tag("simpleType", {"name" => type.name}, tag("restriction", {"base" => "t:#{type.name}"}, facet)))
    end

    def schema(target, form, content)
      namespaces = {"xmlns:xs" => XSD, "xmlns:t" => TARGET, "xmlns:b" => OTHER}
      tag("schema", {**namespaces, "targetNamespace" => target, **form}, content)
    end

    def valid_value(type)
      pick(values_of(type)[0]) || ""
    end

    def values_of(type) = type.is_a?(String) ? BUILT_IN.fetch(type.delete_prefix("xs:")) : type.values

    def value(type) = chance(25) ? (pick(values_of(type)[1]) || "") : valid_value(type)

    # A derived type can have elements of its parent.
    MAX_DEPTH = 6
    MAX_ELEMENTS = 500

    def instance(element)
      @depth += 1
      @elements += 1
      build(element)
    ensure
      @depth -= 1
    end

    def build(element)
      element = pick([element, *element.members])
      prefix = {TARGET => "t:", OTHER => "b:"}.fetch(element.namespace) { @qualified ? "t:" : "" }
      node = Node.new("#{prefix}#{element.name}", {}, [])
      if element.nillable && chance(6)
        node.attributes["xsi:nil"] = "true"
        add_attributes(node, element.type) if element.type.is_a?(Complex)
        return node
      end
      return node if @depth > MAX_DEPTH || @elements > MAX_ELEMENTS

      type = element.type
      if element.default && chance(3)
        node.children << self.class.escape(element.default[1]) if chance(2)
      elsif type.is_a?(Complex)
        derived = @complexes.select { |other| other.parent == type }
        if derived.any? && (type.abstract || chance(4))
          type = pick(derived)
          node.attributes["xsi:type"] = "t:#{type.name}"
        end
        add_attributes(node, type)
        fill(node, type)
      else
        node.children << self.class.escape(value(type))
      end
      node
    end

    def add_attributes(node, type)
      add_attributes(node, type.parent) if type.parent
      type.attributes.each do |attribute|
        next if (attribute.use == "prohibited") ? !chance(20) : (attribute.use != "required" && chance(2))

        node.attributes[attribute.name] = (attribute.default && chance(2)) ? attribute.default[1] : value(attribute.type)
      end
    end

    def fill(node, type)
      if type.text
        node.children << self.class.escape(value(type.text))
        return
      end
      fill(node, type.parent) if type.derivation == "extension"
      node.children.concat(sample(type.content)) if type.content
      node.children.insert(rand(0..node.children.length), "text") if type.mixed && chance(2)
    end

    def sample(particle)
      return [] if @elements > MAX_ELEMENTS

      highest = (particle.max == "unbounded") ? particle.min + 3 : particle.max
      Array.new(rand(particle.min..highest)) { sample_once(particle) }.flatten
    end

    def sample_once(particle)
      case particle
      when Element then [instance(particle)]
      when Wildcard then [pick([Node.new("b:w", {}, []), Node.new("w", {}, []), Node.new("t:w", {}, []), Node.new("b:w", {"a" => "1"}, ["x"])])]
      else
        case particle.kind
        when "sequence" then particle.items.flat_map { sample(_1) }
        when "choice" then sample(pick(particle.items))
        else particle.items.shuffle(random: @random).flat_map { sample(_1) }
        end
      end
    end

    TEXTS = ["", "x", "0", "1", "01", "1.0", " ", "true", "a b", "2024-01-01", "\u00a0"].freeze

    def mutate(root)
      node = pick(root.nodes)
      nodes = node.children.grep(Node)
      case rand(12)
      when 0 then node.children.delete(pick(nodes))
      when 1 then pick(nodes)&.then { |child| node.children.insert(rand(0..node.children.length), child.copy) }
      when 2 then node.children.reverse!
      when 3 then node.children.insert(rand(0..node.children.length), pick(root.nodes).copy)
      when 4, 5 then node.children = [pick(TEXTS)]
      when 6 then node.attributes.delete(pick(node.attributes.keys))
      when 7 then pick(node.attributes.keys)&.then { |name| node.attributes[name] = pick(TEXTS) }
      when 8 then node.attributes[pick(["extra", "b:extra", "t:extra", "xml:lang"])] = "x"
      when 9 then node.attributes["xsi:nil"] = pick(%w[true false 1 0])
      when 10 then node.attributes["xsi:type"] = pick([*@complexes, *@simples].map { "t:#{_1.name}" } + %w[xs:string xs:int xs:anyType t:nope])
      else node.children.insert(rand(0..node.children.length), pick(["<!--c-->", "<?p i?>", "text", " \n"]))
      end
    end
  end
end
