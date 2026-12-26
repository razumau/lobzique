# frozen_string_literal: true

# Fuzzes lobzique through its Ruby API. The bindings of the extension,
# the object model and the ported Ruby layer then run on fuzzed input,
# under ASan, with GC and compaction in between (README, "Safety checks"). Run
# it with `rake fuzz:ruby`, which builds the extension for it.
#
# The input is a byte of options, markup, a NUL, then operations of four bytes
# each, as in fuzz/fuzz_targets/dom.rs. The markup is parsed into a sanitizer
# document and into a fragment. Slices of it give the names, text, markup
# and queries for the operations. The operations edit, copy, search, scrub
# and serialize nodes from a pool, drop nodes from it, collect garbage
# and compact, and run XPath functions that edit the tree.
#
# Crashes, ASan reports and panics (which Ruby gets as `fatal`) fail the run.
# These also fail it:
# - an exception outside EXPECTED that Nokogiri does not raise when it runs
#   the same operations from the same state;
# - sanitized output that changes when it is sanitized again or parsed again,
#   where the output of Rails::HTML5 does not (plan.md, "Sanitizer properties"),
#   and a sanitizer that raises where Rails::HTML5 does not.

require_relative "harness"
require "lobzique/sanitizer"
require_relative "../../test/differential/sanitize"

module RubyApiFuzz
  CONFIGS = Differential::SanitizeHarness::CONFIGS.values
  SCRUBBERS = %i[strip prune escape whitewash unprintable targetblank noopener noreferrer].freeze

  # What one implementation needs, by its root module
  Implementation = Data.define(:root, :document, :fragment, :vendor)

  LOBZIQUE = Implementation.new(
    root: Lobzique, document: Lobzique::Sanitizer::Document,
    fragment: Lobzique::Sanitizer::DocumentFragment, vendor: Lobzique::Sanitizer
  )
  NOKOGIRI = Implementation.new(
    root: Nokogiri, document: Loofah::HTML5::Document,
    fragment: Loofah::HTML5::DocumentFragment, vendor: Rails::HTML5::Sanitizer
  )

  IMPLEMENTATIONS = {lobzique: LOBZIQUE, nokogiri: NOKOGIRI}.freeze

  class Run < RubyFuzz::Run
    private

    def parse
      parse_options = (@options & 0x80 == 0) ? {} : {max_errors: 10}
      @documents = [@impl.document.parse(@markup, **parse_options), @impl.root::HTML5::Document.new]
      @fragment = @impl.fragment.parse(@markup)
      [@documents[0], @fragment, @documents[1]].each { |top| collect(top) }
    end

    def operate_specific(node, flags) = node.scrub!(SCRUBBERS[flags % SCRUBBERS.length])
  end

  class << self
    include RubyFuzz::Judge

    def test_one_input(data)
      options = data.getbyte(0) or return
      start_clock
      markup, ops = data.byteslice(1..).split("\0", 2)
      markup ||= +""
      markup.force_encoding(Encoding::UTF_8) if options & 0x40 != 0
      ops = (ops || "").bytes.first(256)
      ops = ops.first(ops.length / 4 * 4)

      check_sanitizer(options, markup)
      judge do |name, states|
        Run.new(IMPLEMENTATIONS.fetch(name), options, markup, ops, states: states)
      end
      0
    end

    private

    # One of the differential's configurations, picked by the options byte
    def check_sanitizer(options, markup)
      config = CONFIGS[options % CONFIGS.length]
      broken = properties(LOBZIQUE, markup, *config)
      return if broken.empty?

      expected_parsed, expected = oracle do
        [parsed(NOKOGIRI, markup), properties(NOKOGIRI, markup, *config).transform_values(&:first)]
      end
      return unless expected

      # Input parsed differently (as known.yml's is) gives different output,
      # whose properties don't compare; an exception is wrong either way
      same_parse = expected_parsed == parsed(LOBZIQUE, markup)
      broken.each do |property, (before, after)|
        next if (property == :raises) ? expected[:raises] == before : !same_parse || expected.key?(property)

        message = if property == :raises
          "raises #{before}: #{after}; Rails::HTML5 #{expected[:raises] ? "raises #{expected[:raises]}" : "doesn't"}"
        else
          "#{property} changes #{before.inspect} to #{after.inspect}; Rails::HTML5 doesn't"
        end
        raise RubyFuzz::Failure, "#{config.inspect}: #{message}"
      end
    end

    # The properties the sanitized output breaks, each with what it was and
    # what it became, or the exception sanitizing raised
    def properties(impl, markup, sanitizer, arguments, options)
      instance = impl.vendor.public_send(sanitizer).new(**arguments)
      output = instance.sanitize(markup, options)
      return {} if output.nil?

      {
        twice: instance.sanitize(output, options),
        reparsed: impl.root::HTML5::DocumentFragment.parse(output).to_html
      }.filter_map { |property, again| [property, [output, again]] if again.b != output.b }.to_h
    rescue StandardError, NotImplementedError => e
      {raises: [name(e), e.message]}
    end

    def parsed(impl, markup)
      impl.root::HTML5::DocumentFragment.parse(markup).to_html.b
    rescue => e
      name(e)
    end
  end
end

RubyFuzz.run { |data| RubyApiFuzz.test_one_input(data) }
