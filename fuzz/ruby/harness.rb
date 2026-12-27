# frozen_string_literal: true

# What the fuzz targets of the Ruby API share: the operations on trees, and Nokogiri
# as the judge of the exceptions that lobzique raises.
#
# Nokogiri runs only to judge an input, in a child process: it can loop
# forever or crash on the trees that the operations make.

require "fiddle"
require "ruzzy"
require "stringio"
require "nokogiri"
require "lobzique"
require_relative "../../test/differential/harness"

module RubyFuzz
  SELECTORS = Differential::Harness::SELECTORS
  XPATHS = Differential::Harness::XPATHS
  ROOT_NAME = Differential::Harness::ROOT_NAME
  POOL_LIMIT = 256
  # Deeper than 64 operations can nest.
  ANCESTRY_LIMIT = 10_000
  # For all oracles of an input. Well below the -timeout of libFuzzer (rake
  # fuzz:ruby).
  ORACLE_SECONDS = 3
  ENCODINGS = %w[UTF-8 ISO-8859-1 US-ASCII UTF-16LE Shift_JIS].freeze
  HREFS = ["", "urn:x", "http://www.w3.org/2000/svg", "http://www.w3.org/1999/xhtml"].freeze

  # Operations, by Run#operate's numbers
  REPARENTING = [0, 1, 2, 3, 4, 5, 9, 10].freeze
  REPARENTING_TO_B = 6
  # What a target adds, in its Run#operate_specific
  SPECIFIC = 24

  # Raised, with their subclasses, for bad arguments, as Nokogiri raises them,
  # or for what lobzique leaves out (ARCHITECTURE.md, "Departures
  # from Nokogiri": XPath::UnsupportedError is an XPath::SyntaxError). They
  # are not replayed on Nokogiri.
  EXPECTED = %w[
    ArgumentError TypeError RangeError EncodingError NotImplementedError
    XML::SyntaxError CSS::SyntaxError
  ].freeze

  class Failure < StandardError; end

  # XPath functions that the fuzzed queries can call, one Handler
  # for each query. The first call with something to edit edits the tree,
  # as a handler may (ARCHITECTURE.md, "XPath and CSS handlers"). Only one call
  # does, because lobzique evaluates again on the edited tree, and an edit
  # that adds a node on every call (reparented text is a copy) would never let
  # it finish.
  class Handler
    def initialize(run)
      @run = run
    end

    def f(nodes, *)
      edit(pool_node(nodes.length), &:unlink)
      nodes
    end

    def g(nodes, *)
      GC.start
      edit(walkable(nodes.first)) { |node| node.add_next_sibling("<i>g</i>") }
      nodes.to_a.length.to_s
    end

    def h(nodes, *)
      children = nodes.select { |node| node.respond_to?(:parent=) && walkable(node) }
      edit(children.empty? ? nil : children) do
        children.each do |node|
          parent = pool_node(node.name.length)
          node.parent = parent if parent
        end
      end
      true
    rescue ArgumentError, RuntimeError
      false
    end

    private

    def edit(target)
      return if @edited || target.nil?

      @edited = true
      yield target
    end

    def pool_node(byte) = walkable(@run.pool_node(byte))

    # As Run#operate skips them
    def walkable(node) = (node unless @run.own_ancestor?(node))
  end

  # The operations on one implementation. A target's subclass has `parse`, which sets
  # `@documents` (two) and `@fragment` and collects their nodes.
  class Run
    attr_reader :log

    def initialize(implementation, options, markup, ops, states: false)
      @impl = implementation
      @options = options
      @markup = markup
      @ops = ops
      @states = states
      @log = []
      @pool = []
    end

    # Parses, runs the operations and serializes everything. Returns, for
    # each of these steps, the exception it raised or nil, and with
    # `states:` what the trees and the pool were before it and whether it was
    # skipped: Nokogiri links a cycle before it raises for it, lobzique does not.
    def call
      outcomes = []
      states = []
      steps.each do |step, operation|
        before = state if @states
        @skipped = false
        @log << operation
        outcomes << attempt { step.call }
        states << [before, @skipped] if @states
        break if outcomes.length == 1 && outcomes[0]
      end
      [outcomes, states]
    end

    def pool_node(byte)
      @pool.empty? ? nil : @pool[byte % @pool.length]
    end

    # A node that moves to another document is copied, and its object points
    # at the copy. The original keeps the object as its node's object. A node
    # left under the original can then be its own ancestor (as in Nokogiri),
    # and walking up never ends.
    def own_ancestor?(node)
      ancestor = node
      ANCESTRY_LIMIT.times do
        return false unless ancestor.respond_to?(:parent) && !ancestor.document? && (ancestor = ancestor.parent)
      end
      true
    end

    private

    def steps
      [
        [-> { parse }, [:parse]],
        *@ops.each_slice(4).map { |op| [-> { operate(*op) }, op] },
        [-> { [*@documents, @fragment].each { |top| serialize(top) } }, [:serialize]]
      ]
    end

    # What a step can change that later steps see: every document the pool
    # reaches, and where each node of the pool is, with its markup if that is in
    # no document. Node types and names stand for nodes, as class names differ
    # between Loofah's documents and lobzique's.
    def state
      return nil unless @documents

      documents = [*@documents, *@pool.map(&:document)].uniq(&:__id__)
      nodes = @pool.map do |node|
        parent = node.parent unless node.document?
        markup = html(node) unless parent || node.document?
        [node.node_type, node.name.b, documents.index { |document| document.equal?(node.document) }, parent&.node_type,
          markup]
      end
      [html(@fragment), *documents.map { |document| html(document) }, *nodes]
    end

    def html(top)
      markup_of(top).b
    rescue StandardError, NotImplementedError => e
      e.class.name.sub(ROOT_NAME, "")
    end

    def markup_of(top) = top.to_html

    def attempt
      yield
      nil
    rescue StandardError, NotImplementedError => e
      e
    end

    def operate(kind, x, y, flags)
      a = pool_node(x)
      b = pool_node(y)
      # A node or markup, for the methods that take either
      arg = (flags & 1 == 0) ? b : text(y, flags)
      @log[-1] = [kind % 34, a&.class&.name, b&.class&.name, arg.is_a?(String) ? arg : nil]
      @skipped = [a, b].any? { |node| own_ancestor?(node) }
      return if @skipped

      case kind % 34
      when 0 then keep(a.add_child(arg))
      when 1 then keep(a.prepend_child(arg))
      when 2 then keep(a.add_previous_sibling(arg))
      when 3 then keep(a.add_next_sibling(arg))
      when 4 then keep(a.replace(arg))
      when 5 then keep(a.swap(arg))
      when 6 then a.parent = b
      when 7 then a.unlink
      when 8 then a.inner_html = text(y, flags)
      when 9 then a.children = arg
      when 10 then keep(a.wrap(arg))
      when 11 then keep(a.dup(flags >> 6))
      when 12 then a[text(x, y)] = text(y, flags)
      when 13 then a.remove_attribute(text(y, flags))
      when 14 then (flags & 2 == 0) ? a.add_class(text(y, flags)) : a.remove_class(text(y, flags))
      when 15 then a.name = text(y, flags)
      when 16 then a.content = text(y, flags)
      when 17 then keep(a.css(selector(y, flags), Handler.new(self)))
      when 18 then keep(a.xpath(xpath(y, flags), Handler.new(self)))
      when 19
        rule = selector(y, flags)
        a.matches?(rule)
        @impl.root::CSS.xpath_for(rule, cache: false)
      when 20 then keep(a.ancestors(selector(y, flags)))
      when 21 then keep(a.fragment(text(y, flags)))
      when 22 then keep(a.parse(text(y, flags)))
      when 23 then read(a, flags)
      when SPECIFIC then operate_specific(a, flags)
      when 25 then keep(document(flags).create_element(text(x, y), text(y, flags)))
      when 26 then keep(create_character_data(document(flags), flags))
      when 27 then document(flags).root = a
      when 28 then @documents[flags & 1] = keep(document(flags).dup(flags >> 6))
      when 29 then forget(x, y)
      when 30 then GC.start
      when 31 then a.add_namespace_definition((text(x, flags) if flags & 1 == 0), HREFS[y % HREFS.length])
      when 32 then a.namespace = (b.namespace if flags & 1 == 0)
      else compact(flags)
      end
    end

    # Up to 63 bytes of the markup, from where `at` points. The length is
    # the top six bits of its byte, apart from the two that pick a branch
    # in the callers.
    def text(at, length)
      start = @markup.bytesize * at / 256
      @markup.byteslice(start, length >> 2)
    end

    def selector(at, flags) = (flags & 2 == 0) ? SELECTORS[at % SELECTORS.length] : text(at, flags)

    def xpath(at, flags)
      return text(at, flags) if flags & 2 != 0

      expression = XPATHS[at % XPATHS.length]
      (flags & 4 == 0) ? expression : "#{expression}[#{%w[f g h][(flags >> 3) % 3]}(.)]"
    end

    def document(flags) = @documents[flags & 1]

    def create_character_data(document, flags)
      string = text(flags, flags)
      case flags % 3
      when 0 then document.create_text_node(string)
      when 1 then document.create_comment(string)
      else document.create_cdata(string)
      end
    end

    def read(node, flags)
      case flags % 13
      when 0 then node.to_html
      when 1 then node.to_xml
      when 2 then node.to_xhtml
      when 3 then node.inner_html
      when 4 then node.text
      when 5 then node.path
      when 6 then node.css_path
      when 7 then node.inspect
      when 8 then node.write_to(StringIO.new, encoding: ENCODINGS[flags % ENCODINGS.length])
      when 9 then node.attribute_nodes.each { |attribute| keep(attribute) }
      when 10 then node.traverse { |descendant| descendant.name }
      when 11 then node.canonicalize(flags % 3, (["svg", "#default"] if flags % 3 == 1), true)
      else node.namespaces
      end
    end

    def serialize(node)
      node.to_html
      node.to_xml
    end

    def keep(result)
      case result
      when @impl.root::XML::NodeSet then result.first(8).each { |node| keep(node) }
      when @impl.root::XML::Node then @pool << result if @pool.length < POOL_LIMIT
      end
      result
    end

    def collect(top)
      keep(top)
      top.traverse do |node|
        keep(node)
        node.attribute_nodes.each { |attribute| keep(attribute) } if node.respond_to?(:attribute_nodes)
      end
    end

    # Drops nodes from the pool, so the only references left to them may be
    # from the tree
    def forget(x, y)
      (y % 8).times { @pool.delete_at(x % @pool.length) unless @pool.length <= 1 }
    end

    def compact(flags)
      if flags & 2 == 0
        GC.compact
      else
        GC.verify_compaction_references(toward: :empty)
      end
    rescue NotImplementedError
      GC.start
    end
  end

  # For the module of a target, whose `test_one_input` calls `start_clock`
  module Judge
    private

    def start_clock
      @oracle_deadline = now + ORACLE_SECONDS
    end

    # The block makes a run on an implementation, with states or not. Fails for
    # an exception that is not in EXPECTED and that Nokogiri doesn't raise.
    def judge
      outcomes, = yield(:lobzique, false).call
      return if outcomes.all? { |error| error.nil? || expected?(error) }

      # Again, with the states to compare
      run = yield(:lobzique, true)
      outcomes, states = run.call
      expected_outcomes, expected_states = oracle do
        outcomes, states = yield(:nokogiri, true).call
        [outcomes.map { |error| error && [name(error), error.message] }, states]
      end
      return unless expected_outcomes

      # Trees that differ (parsed differently, as known.yml lists, or
      # changed differently) can't be compared from there on
      comparable = outcomes.each_index.take_while { |index| states[index] == expected_states[index] }
      index = comparable.find do |step|
        error = outcomes[step]
        expected_name, = expected_outcomes[step]
        error && !expected?(error) && expected_name != name(error) && !departure?(run.log[step], error)
      end
      return if index.nil?

      error = outcomes[index]
      expected_name, expected_message = expected_outcomes[index]
      raise Failure, <<~MESSAGE
        step #{index} #{run.log[index].inspect} raised #{error.class}: #{error.message}
        Nokogiri: #{expected_name ? "#{expected_name}: #{expected_message}" : "no error"}
        steps: #{run.log.inspect}
        #{error.backtrace.first(12).join("\n")}
      MESSAGE
    end

    def expected?(error)
      error.class.ancestors.any? { |ancestor| ancestor.name && EXPECTED.include?(ancestor.name.sub(ROOT_NAME, "")) }
    end

    # Where lobzique refuses on purpose what Nokogiri does (ARCHITECTURE.md,
    # "Departures from Nokogiri")
    def departure?((kind, a, b, markup), error)
      # "attribute values": an Attr has no children, and nothing is linked
      # next to one or in its place, where its element may be a cycle away.
      # The escape scrubber links text next to the node it scrubs.
      nodes = case kind
      when REPARENTING_TO_B then [a, b]
      when *REPARENTING then markup ? [a] : [a, b]
      when SPECIFIC then [a]
      else []
      end
      nodes.any? { |name| name&.end_with?("::Attr") } && error.instance_of?(RuntimeError) &&
        (error.message == "Could not reparent node" || error.message.start_with?("cycle detected"))
    end

    def name(error) = error.class.name.sub(ROOT_NAME, "")

    def now = Process.clock_gettime(Process::CLOCK_MONOTONIC)

    # What the block returns, run in a child process. Nil if the child
    # fails or the input's ORACLE_SECONDS run out, so the input isn't judged.
    def oracle
      reader, writer = IO.pipe
      pid = fork do
        reader.close
        $stderr.reopen(File::NULL)
        quiet_crashes
        writer.write(Marshal.dump(yield))
        exit!(0)
      rescue Exception # rubocop:disable Lint/RescueException
        exit!(1)
      end
      writer.close
      Marshal.load(reader.read) if reader.wait_readable([@oracle_deadline - now, 0].max) # rubocop:disable Security/MarshalLoad
    rescue ArgumentError, TypeError
      nil
    ensure
      reader.close
      Process.kill(:KILL, pid)
      Process.wait(pid)
    end

    # Ends a crash in the oracle's child without the hooks libFuzzer set
    # in its parent, which would save the input as a crash: ASan's death
    # callback, and the handler for the SIGABRT Ruby's crash report ends in
    def quiet_crashes
      Fiddle::Function.new(Fiddle::Handle::DEFAULT["__sanitizer_set_death_callback"], [Fiddle::TYPE_VOIDP],
        Fiddle::TYPE_VOID).call(nil)
    rescue Fiddle::DLError
      # Without ASan
    ensure
      Signal.trap("ABRT", "SYSTEM_DEFAULT")
    end
  end

  def self.run(&target)
    # Ruby traps these, and libFuzzer installs its handlers only for signals
    # that nothing handles. With them, -timeout works inside native code,
    # and a SIGTERM ends the run cleanly.
    %w[ALRM TERM].each { |signal| Signal.trap(signal, "SYSTEM_DEFAULT") }

    Ruzzy.fuzz(target)
  end
end
