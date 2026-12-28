# frozen_string_literal: true

require "bundler/gem_tasks"
require "minitest/test_task"

test_task = Minitest::TestTask.create do |t|
  # test/fixtures/ has upstream test files that are data, not tests to run.
  # test/facade/ runs in its own bundle (test:facade).
  t.test_globs = FileList["test/**/{test_*,*_test}.rb"].exclude("test/fixtures/**/*", "test/facade/**/*")
end

desc "Run the nokogiri facade's tests in its own bundle (test/facade/Gemfile), where lobzique-nokogiri replaces nokogiri"
task "test:facade" => :compile do
  Bundler.with_unbundled_env do
    # An older Gemfile.lock can name a Bundler without overrides, and the `bundle` in PATH can be one:
    # it does not see a Bundler that is only in this bundle's path.
    bundle = [RbConfig.ruby, Gem.loaded_specs.fetch("bundler").bin_file("bundle")]
    env = {"BUNDLE_GEMFILE" => File.expand_path("test/facade/Gemfile", __dir__), "BUNDLER_VERSION" => Bundler::VERSION}
    sh env, *bundle, "install", "--quiet"
    files = FileList["test/facade/test_*.rb"]
    sh env, *bundle, "exec", "ruby", "-e", "ARGV.each { require File.expand_path(_1) }", *files
  end
end

require "standard/rake"

require "rb_sys/extensiontask"

task build: :compile

GEMSPEC = Gem::Specification.load("lobzique.gemspec")

extension = RbSys::ExtensionTask.new("lobzique", GEMSPEC) do |ext|
  ext.lib_dir = "lib/lobzique"
  ext.content_addressable = ENV.key?("RUBY_TARGET")
end

# The default CLEAN globs **/*~ and **/*.bak match upstream files that are data.
CLEAN.exclude("test/fixtures/**/*", "inventory/raw/**/*")

task default: %i[compile test standard]

# make copies the library of the profile over this only when the library
# is newer. After a build with the other profile, compile would keep the old
# binary.
built_binary = File.join(extension.tmp_dir, extension.platform, extension.name, RUBY_VERSION, extension.binary(extension.platform))

namespace :test do
  desc "Run the tests under GC.stress on the extension in lib/, a process per file " \
    "(STRESS_JOBS at a time, default one per CPU)"
  task :stress do
    require "etc"
    require "open3"
    # Each stressed allocation runs a full GC. Its cost grows with the heap.
    # So each file runs alone, to not mark the Rails libraries that another file
    # loads, and without Bundler, whose code is half of a small heap. The slow
    # Rails files start first.
    rails, rest = test_task.test_globs.partition { _1.start_with?("test/sanitizer/", "test/action_text/", "test/rails_dom_testing/") }
    env = Bundler.unbundled_env.merge(
      "RUBYLIB" => $LOAD_PATH.join(File::PATH_SEPARATOR),
      "LOBZIQUE_GC_STRESS" => "1",
      "LOBZIQUE_GC_STRESS_BUILD" => ENV["LOBZIQUE_GC_STRESS_BUILD"]
    )
    queue = Queue.new.tap { |q| (rails + rest).each { q << _1 } }.close
    output = Mutex.new
    failed = []
    Array.new(Integer(ENV.fetch("STRESS_JOBS", Etc.nprocessors))) do
      Thread.new do
        while (file = queue.pop)
          started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
          log, status = Open3.capture2e(env, "#{RbConfig.ruby} #{test_task.make_test_cmd(path: [file])}")
          output.synchronize do
            puts "== #{file} (#{(Process.clock_gettime(Process::CLOCK_MONOTONIC) - started).round}s)", log
            failed << file unless status.success?
          end
        end
      end
    end.each(&:join)
    abort "Failed under GC.stress: #{failed.join(", ")}" if failed.any?
  end

  desc "Run the tests under GC.stress, on a dev build with rb-sys's gc-stress feature"
  task :gc_stress do
    ENV["RB_SYS_CARGO_PROFILE"] = "dev"
    ENV["RB_SYS_EXTRA_CARGO_ARGS"] = "--features gc-stress"
    ENV["LOBZIQUE_GC_STRESS_BUILD"] = "1"
    rm_f built_binary
    Rake::Task["compile"].invoke
    Rake::Task["test:stress"].invoke
  ensure
    rm_f built_binary
  end
end

# Instrumentation of cargo-fuzz, so that libFuzzer sees the coverage
# of the extension.
RUBY_FUZZ_RUSTFLAGS = %w[
  -Zsanitizer=address -Cpasses=sancov-module -Cllvm-args=-sanitizer-coverage-level=4
  -Cllvm-args=-sanitizer-coverage-inline-8bit-counters -Cllvm-args=-sanitizer-coverage-pc-table
  -Cllvm-args=-sanitizer-coverage-trace-compares -Cdebug-assertions -Coverflow-checks
  -Cdebuginfo=line-tables-only
].freeze

namespace :fuzz do
  # `target` is a file of fuzz/ruby/. The seeds are read-only, after the corpus, as
  # the Rust targets have them (fuzz.yml).
  fuzz_ruby = lambda do |target, corpus_name, dictionary, seeds|
    begin
      require "ruzzy"
    rescue LoadError
      abort "The Ruby fuzz targets need Ruzzy: `bundle config set --local with fuzz`, then bundle install with clang (docs/testing.md)"
    end
    ENV["RUSTUP_TOOLCHAIN"] = "nightly"
    # An explicit target keeps the instrumentation out of build scripts and proc
    # macros.
    ENV["CARGO_BUILD_TARGET"] = `rustc -vV`[/^host: (.+)$/, 1]
    ENV["RB_SYS_EXTRA_CARGO_ARGS"] = "-Zbuild-std"
    ENV["RUSTFLAGS"] = RUBY_FUZZ_RUSTFLAGS.join(" ")
    # With fat LTO, ld can't link the coverage counters on aarch64.
    ENV["CARGO_PROFILE_RELEASE_LTO"] = "off"
    Rake::Task["compile"].invoke

    corpus, artifacts = "fuzz/corpus/#{corpus_name}", "fuzz/artifacts/#{corpus_name}/"
    mkdir_p [corpus, artifacts]
    # ASan of the extension needs a runtime in the process. Ruby handles stack
    # overflow on its own signal stack. To detect use after return, ASan moves locals
    # to the heap, where the GC of Ruby doesn't see the objects that they refer to.
    env = {
      "RUBY_FUZZ_TARGET" => target,
      "LD_PRELOAD" => Ruzzy::ASAN_PATH,
      "ASAN_OPTIONS" => "allocator_may_return_null=1:detect_leaks=0:use_sigaltstack=0:detect_stack_use_after_return=0"
    }
    sh env, "fuzz/ruby/trace.rb", corpus, *seeds, "-dict=#{dictionary}", "-max_len=4096", "-timeout=10",
      "-artifact_prefix=#{artifacts}", *ENV.fetch("FUZZOPTS", "").split
  end

  desc "Fuzz the Ruby API with Ruzzy under ASan (fuzz/ruby/api.rb; Linux, nightly Rust, " \
    "the fuzz Gemfile group). FUZZOPTS go to libFuzzer"
  task :ruby do
    seeds = %w[test/fixtures/wpt-parsing/tree-construction test/fixtures/html5lib-tests/tokenizer]
    fuzz_ruby.call("api", "ruby_api", "fuzz/dom.dict", seeds)
  end

  desc "Fuzz the XML API as fuzz:ruby does the HTML5 one (fuzz/ruby/xml.rb)"
  task :ruby_xml do
    files = "test/fixtures/nokogiri/files"
    seeds = "tmp/ruby-xml-seeds"
    mkdir_p seeds
    # The schema mode of the target, with validate_file too
    File.binwrite("#{seeds}/schema", "#{File.binread("#{files}/po.xsd")}\0\x03\x04#{File.binread("#{files}/po.xml")}")
    # script/fetch_xmlconf downloads the conformance suite.
    conformance = %w[xmltest eduni sun].map { |suite| "tmp/xmlconf/#{suite}" }.select { |path| File.directory?(path) }
    fuzz_ruby.call("xml", "ruby_xml", "fuzz/xml.dict", [seeds, files, *conformance])
  end
end

desc "Compare lobzique with Nokogiri::HTML5 (DIFFOPTS='--corpus crawl' etc., see script/differential)"
task differential: :compile do
  ruby "-Ilib", "script/differential", *ENV.fetch("DIFFOPTS", "").split
end

desc "Report how much of the in-scope Nokogiri API (inventory/contract.yml) is implemented"
task progress: :compile do
  ruby "-Ilib", "script/progress.rb"
end

namespace :progress do
  desc "Like progress, and list the entries not implemented yet"
  task missing: :compile do
    ruby "-Ilib", "script/progress.rb", "--missing"
  end
end
