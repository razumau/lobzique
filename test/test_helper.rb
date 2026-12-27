# frozen_string_literal: true

$LOAD_PATH.unshift File.expand_path("../lib", __dir__)
require "lobzique"

require "minitest/autorun"

module DeprecationWarnings
  # Nokogiri's deprecation warnings need both, and only `rake test` passes -w
  def with_deprecation_warnings
    verbose, deprecated = $VERBOSE, Warning[:deprecated]
    $VERBOSE, Warning[:deprecated] = true, true
    yield
  ensure
    $VERBOSE, Warning[:deprecated] = verbose, deprecated
  end
end

Minitest::Test.include(DeprecationWarnings)

module GCStressExemption
  def unstressed
    stress, GC.stress = GC.stress, false
    yield
  ensure
    GC.stress = stress
  end
end

Minitest::Test.include(GCStressExemption)

module CompactionVerification
  def verify_compaction
    skip "needs GC.verify_compaction_references" unless GC.respond_to?(:verify_compaction_references)

    # Before 3.4, compaction leaves a stale method entry in a `super` call cache
    # whose class was collected, and the verifier can segfault on it. This
    # compaction invalidates such caches and the next GC frees them.
    if RUBY_VERSION < "3.4"
      GC.compact
      GC.start
    end
    GC.verify_compaction_references(expand_heap: true, toward: :empty)
  rescue NotImplementedError
    skip "this platform can't compact"
  end
end

Minitest::Test.include(CompactionVerification)

if ENV["LOBZIQUE_GC_STRESS"]
  # Collect garbage on every allocation while a test runs, so a Ruby object
  # that Rust holds without marking gets freed while it is still in use.
  module GCStress
    attr_writer :warm_up

    # Unstressed first: what loads at first use (Action Text's autoloads,
    # I18n's backend) takes minutes under GC.stress. Not on the gc-stress
    # build, which collects around every C API call anyway, so a warm-up
    # costs about half as much as the stressed run
    WARM_UP = !ENV["LOBZIQUE_GC_STRESS_BUILD"]

    def run
      self.class.new(name).tap { _1.warm_up = true }.run if WARM_UP && stressed?
      super
    end

    def before_setup
      super
      GC.stress = true if stressed?
    end

    def stressed? = gc_stress? && !@warm_up

    # Nokogiri's C code isn't GC.stress-safe (XPath handler results lose their node set)
    def gc_stress?
      !(defined?(root) && root.equal?(Nokogiri))
    end

    def after_teardown
      GC.stress = false
      super
    end
  end

  Minitest::Test.prepend(GCStress)
end
