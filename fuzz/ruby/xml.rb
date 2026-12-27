# frozen_string_literal: true

# Fuzzes the XML API of lobzique as api.rb fuzzes the HTML5 one: under ASan, with GC
# and compaction in between. Run it with `rake fuzz:ruby_xml`.
#
# The input is markup, a NUL, a byte that picks one of MODES, and the parameters of
# the mode. The options come last so that XML files are inputs as they are. One
# without a NUL runs all the modes.
#
# - tree: the operations of api.rb on an XML document, a fragment of it and an HTML
#   document, so that nodes move between them.
# - streams: the document as a string and in pieces, in several encodings. Reader
#   and SAX must give the same for both, and PushParser the same as SAX. All of them
#   and a STRICT parse must agree on whether it is well-formed.
# - callbacks: handlers and IOs that raise, call the parser they are called by,
#   change its input or collect garbage.
# - schema: the markup is a schema, the parameters are a document.
# - builder: calls of Builder.
#
# Crashes, ASan reports and panics (which Ruby gets as `fatal`) fail the run, and so does
# an exception outside EXPECTED that Nokogiri does not raise for the same calls.
# What Nokogiri returns is not compared: script/differential does that.

require_relative "harness"
require "tempfile"

module RubyXmlFuzz
  ROOTS = {lobzique: Lobzique, nokogiri: Nokogiri}.freeze
  # Those that lobzique reads (ARCHITECTURE.md, "XML parse options"). Others let
  # Nokogiri load files.
  PARSE_OPTIONS = %i[RECOVER NOBLANKS HUGE].freeze
  ENCODINGS = [nil, "UTF-8", "ISO-8859-1", "Shift_JIS", "EUC-JP", "UTF-16LE", "UTF-16BE", "windows-1252",
    "GB18030", "ISO-2022-JP", "x-unknown"].freeze
  C14N_MODES = 3
  MAX_DEPTH = 32

  def self.parse_options(root, flags)
    PARSE_OPTIONS.each_with_index.sum { |name, bit| flags[bit] * root::XML::ParseOptions.const_get(name) }
  end

  # The operations on XML
  class TreeRun < RubyFuzz::Run
    Implementation = Data.define(:root)

    def initialize(root, ...)
      super(Implementation.new(root), ...)
    end

    private

    def parse
      root = @impl.root
      options = RubyXmlFuzz.parse_options(root, @options)
      document = root::XML::Document.parse(@markup, nil, nil, options)
      @documents = [document, root::HTML5::Document.parse(@markup)]
      @fragment = root::XML::DocumentFragment.new(document, @markup, options: options)
      [document, @fragment, @documents[1]].each { |top| collect(top) }
    end

    # Nokogiri's to_html can change an XML document (ARCHITECTURE.md, Departures).
    def markup_of(top) = top.to_xml

    def operate_specific(node, flags)
      document = node.document
      case flags % 6
      when 0 then document.remove_namespaces!
      when 1 then document.collect_namespaces
      when 2 then canonicalize(node, flags)
      when 3 then document.namespace_inheritance = flags & 0x80 != 0
      when 4 then keep(node.parse(text(flags, flags), RubyXmlFuzz.parse_options(@impl.root, flags >> 5)))
      else node.namespace_scopes
      end
    end

    # The block picks nodes, and can change the tree while it is written.
    def canonicalize(node, flags)
      calls = 0
      node.document.canonicalize((flags >> 3) % C14N_MODES, nil, flags & 0x20 != 0) do |found, _parent|
        calls += 1
        GC.start if calls == 2
        node.unlink if calls == 3 && flags & 0x40 != 0 && !node.document?
        !found.equal?(node)
      end
    end
  end

  # A scenario with one outcome, for Judge
  class Scenario
    # Raised by handlers and IOs
    class Interruption < ArgumentError; end

    attr_reader :log

    def initialize(root, markup, parameters)
      @root = root
      @markup = markup
      @parameters = parameters
      @log = [[self.class.name]]
    end

    def call
      outcome = begin
        perform
        nil
      rescue StandardError, NotImplementedError => e
        e
      end
      [[outcome], [nil]]
    end

    private

    def parameter(index) = @parameters.getbyte(index) || 0

    # Up to 31 bytes of the markup
    def text(at, length)
      @markup.byteslice(@markup.bytesize * at / 256, length % 32).force_encoding(Encoding::UTF_8)
    end
  end

  # Gives pieces of at most `size` bytes. The block can change what a read returns.
  class PieceIO
    def initialize(string, size, &block)
      @io = StringIO.new(string)
      @size = size
      @block = block
    end

    def read(length = nil)
      piece = length ? @io.read([length, @size].min) : @io.read
      @block ? @block.call(piece) : piece
    end

    def close = nil
  end

  # Parsers with callbacks that misbehave at a chosen call
  class Callbacks < Scenario
    CALLBACKS = %i[xmldecl start_document end_document start_element_namespace end_element_namespace characters
      reference comment cdata_block processing_instruction warning error].freeze

    private

    def perform
      kind, @moment, @action, size, flags = Array.new(5) { |index| parameter(index) }
      @moment %= 32
      @calls = 0
      @source = @markup.dup
      @options = RubyXmlFuzz.parse_options(@root, flags)
      @io = PieceIO.new(@source, size + 1) { |piece| act(piece) }
      case kind % 5
      when 0 then sax { |parser, setup| parser.parse_memory(@source, &setup) }
      when 1 then sax { |parser, setup| parser.parse_io(@io, &setup) }
      when 2 then push(size + 1)
      when 3 then read(@root::XML::Reader.new(@source, options: @options))
      else read(@root::XML::Reader.new(@io, options: @options))
      end
    end

    def sax
      parser = @root::XML::SAX::Parser.new(handler)
      yield parser, lambda { |context|
        context.replace_entities = @options.odd?
        @context = context
        @again = -> { context.parse_with(parser) }
        @replace = -> { parser.document = @root::XML::SAX::Document.new }
      }
    end

    def push(size)
      parser = @root::XML::SAX::PushParser.new(handler)
      parser.options = @options
      @again = -> { parser << "<again>" }
      @finish = -> { parser.finish }
      @replace = -> { parser.document = @root::XML::SAX::Document.new }
      @source.dup.bytes.each_slice(size) { |piece| parser << piece.pack("C*") }
      parser.finish
    end

    def read(reader)
      @again = -> { reader.read }
      @finish = -> { reader.outer_xml }
      reader.each do |node|
        act(nil)
        Streams.answers(node)
        node.inner_xml if @calls % 4 == 0
      end
    end

    def handler
      run = self
      Class.new(@root::XML::SAX::Document) do
        CALLBACKS.each { |name| define_method(name) { |*| run.act(nil) } }
      end.new
    end

    public

    # Returns `result` unless it is time to do something else.
    def act(result)
      @calls += 1
      return result unless @calls == @moment + 1

      case @action % 12
      when 0 then raise Interruption
      when 1 then GC.start
      when 2 then GC.compact if GC.respond_to?(:compact)
      when 3 then @again&.call
      when 4 then (@finish || @again)&.call
      when 5 then @replace&.call
      when 6 then @source.clear
      when 7 then @source.replace("<x>" * 64)
      when 8 then return ""
      when 9 then return 1
      when 10 then [@context&.line, @context&.column]
      else result&.clear
      end
      result
    end
  end

  class SchemaRun < Scenario
    private

    def perform
      parsed = @root::XML::Document.parse(@markup, options: 0)
      return if loads_files?(parsed)

      schema = @root::XML::Schema.from_document(parsed)
      parsed = nil # rubocop:disable Lint/UselessAssignment
      GC.start if parameter(0)[0] == 1
      schema.errors.each(&:to_s)
      document = @root::XML::Document.parse(@parameters.byteslice(1..) || "", options: parameter(0)[1])
      errors = schema.validate(document) + validate_file(schema)
      errors.each { |error| [error.to_s, error.path, error.line] }
    end

    def validate_file(schema)
      return [] if parameter(0)[2] == 0

      Tempfile.create("document") do |file|
        file.binmode
        file.write(@parameters.byteslice(1..))
        file.close
        schema.validate(file.path)
      end
    end

    # Locations are not for the fuzzer to choose.
    def loads_files?(document)
      !document.internal_subset.nil? ||
        document.xpath("//@*").any? { |attribute| attribute.node_name == "schemaLocation" }
    end
  end

  class BuilderRun < Scenario
    private

    def perform
      @calls = @parameters.byteslice(1..).to_s.bytes.each_slice(4).select { |call| call.length == 4 }
      if parameter(0)[0] == 1
        # STRICT, since what is recovered can differ.
        document = @root::XML::Document.parse(@markup, options: 0)
        @root::XML::Builder.with(document.root) { |xml| build(xml, 0) }
        document.to_xml
      else
        inherits = parameter(0)[1] == 1
        @root::XML::Builder.new(namespace_inheritance: inherits) do |xml|
          (parameter(0)[2] == 1) ? build(xml, 0) : xml.root("xmlns:p" => "urn:p") { |inner| build(inner, 0) }
        end.to_xml
      end
    end

    # A block takes the calls up to the one that ends it.
    def build(xml, depth)
      while (kind, x, y, flags = @calls.shift)
        case kind % 10
        when 0 then return
        when 1 then element(xml, text(x, y), text(y, flags))
        when 2 then element(xml, text(x, y), "xmlns" => "urn:x", "xmlns:p" => text(y, flags))
        when 3 then element(xml, text(x, y)) { |inner| build(inner, depth + 1) } if depth < MAX_DEPTH
        when 4 then xml.text(text(x, y))
        when 5 then xml.cdata(text(x, y))
        when 6 then xml.comment(text(x, y))
        when 7 then xml << text(x, y)
        when 8 then element(xml[(flags[0] == 1) ? "p" : text(y, flags)], text(x, y))
        else element(xml, "a")[text(x, y)] = text(y, flags)
        end
        GC.start if flags == 0xFF
      end
    end

    # Never `public_send`: the name could be that of a method, such as `system`.
    def element(xml, name, *arguments, &block)
      xml.method_missing(:"#{name}_", *arguments, &block)
    end
  end

  # What the parsers of lobzique say about one document, read in different ways
  class Streams
    XML = Lobzique::XML
    CALLBACKS = Callbacks::CALLBACKS

    ANSWERS = %i[node_type name local_name prefix namespace_uri depth value value? lang base_uri empty_element?
      attributes? attribute_count attributes default?].freeze

    def self.answers(node) = ANSWERS.map { |name| node.public_send(name) }

    # Joins adjacent text, since pieces can split it.
    class Log < XML::SAX::Document
      attr_reader :calls

      def initialize
        super
        @calls = []
      end

      CALLBACKS.each do |name|
        define_method(name) do |*arguments|
          if name == :characters && @calls.last&.first == name
            @calls.last[1] += arguments.first
          else
            @calls << [name, *arguments.map { |argument| argument.is_a?(Array) ? argument.map(&:to_a) : argument }]
          end
        end
      end
    end

    def initialize(markup, parameters)
      encoding, size, flags = Array.new(3) { |index| parameters.getbyte(index) || 0 }
      @label = ENCODINGS[encoding % ENCODINGS.length]
      @markup = (flags[3] == 1) ? transcode(markup) : markup
      @size = size + 1
      @options = RubyXmlFuzz.parse_options(Lobzique, flags & ~1)
      @replaces_entities = flags[4] == 1
      # An offset of the reader's look ahead
      @look = flags >> 5
    end

    def check
      return if @markup.empty?

      check_readers
      check_sax
      check_push
    end

    private

    # Text that the encoding has, so that more than its errors is tested
    def transcode(markup)
      return markup if @label.nil? || @label == "x-unknown"

      markup.dup.force_encoding(Encoding::UTF_8).scrub.encode(@label, undef: :replace).b
    end

    def pieces = PieceIO.new(@markup, @size)

    def check_readers
      whole = read(@markup)
      same("Reader of an IO", read(pieces), whole)
      parsed = well_formed? { XML::Document.parse(@markup, nil, @label, @options) }
      same("Document.parse and Reader, well-formed", parsed, whole.last != :failed)
    end

    def read(source)
      nodes = []
      reader = XML::Reader.new(source, nil, @label, @options)
      well_formed = well_formed? do
        reader.each do |node|
          nodes << Streams.answers(node)
          nodes << [node.inner_xml, node.outer_xml] if nodes.length % 8 == @look
        end
      end
      nodes << reader.errors.map(&:message) << reader.encoding
      nodes << :failed unless well_formed
      nodes
    end

    def check_sax
      return if @label == "x-unknown"

      whole = sax { |parser, setup| parser.parse_memory(@markup, &setup) }
      same("SAX of an IO", sax { |parser, setup| parser.parse_io(pieces, &setup) }, whole)
    end

    def sax
      log = Log.new
      setup = ->(context) { context.replace_entities = @replaces_entities }
      yield XML::SAX::Parser.new(log, @label), setup
      log.calls
    end

    # A PushParser takes no encoding.
    def check_push
      log = Log.new
      parser = XML::SAX::PushParser.new(log)
      parser.options = XML::ParseOptions::RECOVER
      parser.replace_entities = @replaces_entities
      push(parser)
      expected = Log.new
      XML::SAX::Parser.new(expected).parse_memory(@markup) { |context| context.replace_entities = @replaces_entities }
      same("PushParser and SAX", log.calls, expected.calls)

      pushed = well_formed? { push(XML::SAX::PushParser.new) }
      parsed = well_formed? { XML::Document.parse(@markup, options: 0) }
      same("PushParser and Document.parse, well-formed", pushed, parsed)
    end

    def push(parser)
      @markup.bytes.each_slice(@size) { |piece| parser << piece.pack("C*") }
      parser.finish
    end

    def well_formed?
      yield
      true
    rescue XML::SyntaxError
      false
    end

    def same(what, actual, expected)
      return if actual == expected

      if actual.is_a?(Array)
        index = actual.zip(expected).index { |a, b| a != b } || actual.length
        actual, expected = actual[index], expected[index]
      end
      raise RubyFuzz::Failure, "#{what} (#{@label.inspect}, pieces of #{@size}): #{actual.inspect}, not #{expected.inspect}"
    end
  end

  MODES = %i[tree streams callbacks schema builder].freeze
  SCENARIOS = {callbacks: Callbacks, schema: SchemaRun, builder: BuilderRun}.freeze

  class << self
    include RubyFuzz::Judge

    def test_one_input(data)
      start_clock
      markup, rest = data.split("\0", 2)
      markup ||= +""
      mode = rest&.getbyte(0)
      parameters = rest&.byteslice(1..) || ""
      modes = mode ? [MODES[mode % MODES.length]] : MODES
      modes.each { |name| run(name, markup, parameters) }
      0
    end

    private

    def run(mode, markup, parameters)
      case mode
      when :streams then Streams.new(markup, parameters).check
      when :tree
        options, *ops = parameters.bytes.first(257)
        ops = ops.first(ops.length / 4 * 4)
        judge { |name, states| TreeRun.new(ROOTS.fetch(name), options || 0, markup, ops, states: states) }
      else
        judge { |name, _states| SCENARIOS.fetch(mode).new(ROOTS.fetch(name), markup, parameters) }
      end
    end
  end
end

RubyFuzz.run { |data| RubyXmlFuzz.test_one_input(data) }
