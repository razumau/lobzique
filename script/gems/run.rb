# frozen_string_literal: true

# Runs the suites of gems that depend on nokogiri (suites.yml) twice: on
# Nokogiri (baseline), and with lobzique-nokogiri in its place (facade). Exits
# with 1 if the facade does anything but fail the tests listed in suites.yml on top
# of the baseline's failures (docs/gem-suites.md).
#
# The files of a checkout are not changed: a Gemfile added to it evaluates its own.
# Everything goes into tmp/gems, logs and failing test names into tmp/gems/out. Uses the
# Ruby running this script, and the build of lobzique in lib/.
#
#   ruby script/gems/run.rb [--jobs N] [--shard I/N] [--lock] [NAME...]
#
# --lock resolves the newest gem versions into script/gems/locks first.

require "bundler"
require "etc"
require "fileutils"
require "json"
require "optparse"
require "yaml"
require_relative "../suite_runner"

ROOT = File.expand_path("../..", __dir__)
TMP = File.join(ROOT, "tmp/gems")
LOCKS = File.join(__dir__, "locks")
NOKOGIRI = File.read(File.join(ROOT, "Gemfile.lock"))[/^    nokogiri \(([\d.]+)/, 1]
MODES = %w[baseline facade].freeze
PLATFORMS = %w[x86_64-linux arm64-darwin].freeze
# The `bundle` in PATH can be older than the one with overrides that runs this.
BUNDLE = [RbConfig.ruby, Gem::Specification.find_by_name("bundler", Bundler::VERSION).bin_file("bundle")].freeze
TIMEOUT = 600
INSTALL = Mutex.new

# One gem of suites.yml
class Suite
  class Failed < StandardError; end

  attr_reader :name

  def initialize(name, options)
    @name = name
    @options = options
    @src = File.join(TMP, "src", name)
    @out = File.join(TMP, "out", name)
  end

  def run(lock:)
    FileUtils.rm_rf(@out)
    FileUtils.mkdir_p(@out)
    quietly("checkout") { |log| checkout(log) }
    lock_gems if lock
    install_baseline
    install_facade
    results = MODES.to_h { |mode| [mode, run_suite(mode)] }
    compare(*results.values_at(*MODES))
  rescue Failed, SystemCallError, KeyError => e
    {name:, problems: [e.message]}
  end

  private

  def known = @options.fetch("known", {}).values.flatten

  def unstable = @options.fetch("unstable", {}).values.flatten

  def own_gemfile = File.expand_path(@options.fetch("gemfile", "Gemfile"), @src)

  # Beside its own, because suites look for files in Bundler.root.
  def gemfile(mode) = File.join(File.dirname(own_gemfile), "Gemfile.suite-#{mode}")

  def lockfile = File.join(LOCKS, "#{@name}.lock")

  def env(mode)
    {
      "LANG" => "C.UTF-8",
      "TZ" => "UTC",
      "BUNDLE_GEMFILE" => gemfile(mode),
      # The .bundle/config of a checkout does not apply.
      "BUNDLE_APP_CONFIG" => File.join(TMP, "config", @name),
      "BUNDLE_PATH" => File.join(TMP, "bundle"),
      "BUNDLE_WITHOUT" => @options["without"],
      "BUNDLER_VERSION" => Bundler::VERSION,
      # Some suites have other gems or tests on CI.
      "CI" => nil,
      **@options.fetch("env", {})
    }
  end

  def quietly(step)
    log = File.join(@out, "#{step}.log")
    yield(log) or raise Failed, "#{step} failed, see #{log}"
  end

  def execute(vars, *cmd, chdir:, log:)
    system(SuiteRunner.env(vars), *cmd, chdir:, out: [log, "a"], err: [:child, :out], in: File::NULL, unsetenv_others: true)
  end

  def checkout(log)
    commit = @options.fetch("ref")
    FileUtils.mkdir_p(@src)
    git = ->(*args) { execute({"GIT_TERMINAL_PROMPT" => "0"}, "git", *args, chdir: @src, log:) }
    return false unless git.call("init", "-q")
    unless git.call("cat-file", "-e", "#{commit}^{commit}")
      git.call("fetch", "-q", "--depth", "1", "https://github.com/#{@options.fetch("repo")}.git", commit) or return false
    end
    reset(log) && (!@options["submodules"] || git.call("submodule", "update", "-q", "--init", "--depth", "1"))
  end

  def reset(log)
    execute({}, "git", "checkout", "-q", "-f", @options.fetch("ref"), chdir: @src, log:) &&
      execute({}, "git", "clean", "-q", "-ffdx", "-e", "Gemfile.suite-*", chdir: @src, log:)
  end

  def write_gemfile(mode, nokogiri)
    source = File.exist?(own_gemfile) ? "eval_gemfile #{own_gemfile.dump}" : %(source "https://rubygems.org")
    # Bundler has no DSL to replace a gem, and its `override` ignores the
    # development dependencies of a gemspec. Old gemspecs ask for an old bundler.
    File.write(gemfile(mode), <<~RUBY)
      #{source}
      source "https://rubygems.org" if @sources.global_rubygems_source.remotes.empty?
      replaced = #{["nokogiri", "bundler", *@options.fetch("gems", {}).keys].inspect}
      @dependencies.reject! { replaced.include?(_1.name) }
      #{@options.fetch("gems", {}).map { |gem, version| "gem #{gem.dump}, #{version.inspect}" if version }.compact.join("\n")}
      #{nokogiri}
    RUBY
  end

  def write_baseline_gemfile = write_gemfile("baseline", "gem \"nokogiri\", #{@options.fetch("nokogiri", NOKOGIRI).dump}")

  def lock_gems
    write_baseline_gemfile
    FileUtils.rm_f("#{gemfile("baseline")}.lock")
    quietly("lock") do |log|
      execute(env("baseline"), *BUNDLE, "lock", "--add-platform", *PLATFORMS, chdir: @src, log:)
    end
    FileUtils.cp("#{gemfile("baseline")}.lock", lockfile)
  end

  def install(mode, **vars)
    quietly("install-#{mode}") do |log|
      INSTALL.synchronize { execute(env(mode).merge(vars), *BUNDLE, "install", "--quiet", chdir: @src, log:) }
    end
  end

  def install_baseline
    raise Failed, "no #{lockfile}, run with --lock" unless File.exist?(lockfile)
    write_baseline_gemfile
    FileUtils.cp(lockfile, "#{gemfile("baseline")}.lock")
    install("baseline", "BUNDLE_FROZEN" => "true")
  end

  def install_facade
    lock = File.read(lockfile)
    overrides = SuiteRunner.nokogiri_overrides(lock)
    write_gemfile("facade", %(gem "lobzique-nokogiri", path: #{ROOT.dump}\n#{overrides}))
    File.write("#{gemfile("facade")}.lock", lock)
    install("facade")
    locked = versions(lock)
    moved = versions(File.read("#{gemfile("facade")}.lock")).select { |gem, version| locked.fetch(gem, version) != version }
    raise Failed, "the facade's bundle has other versions: #{moved.inspect}" if moved.any?
  end

  def versions(lock) = Bundler::LockfileParser.new(lock).specs.to_h { [_1.name, _1.version.to_s] }

  def run_suite(mode)
    log, json, used = %w[log json nokogiri].map { File.join(@out, "#{mode}.#{_1}") }
    quietly("reset") { reset(_1) }
    home = File.join(TMP, "home", @name)
    FileUtils.mkdir_p(home)
    vars = env(mode).merge(
      "HOME" => home,
      "RUBYOPT" => "-r#{File.join(__dir__, "preload.rb")}",
      "SUITE_NOKOGIRI_LOG" => used,
      "SEED" => "1" # Minitest
    )
    started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    status = spawn_suite(vars, commands(json), log)
    seconds = (Process.clock_gettime(Process::CLOCK_MONOTONIC) - started).round
    names = File.exist?(used) ? File.readlines(used, chomp: true).uniq : []
    result = merge([
      (SuiteRunner.rspec_result(json) if @options["rspec"]),
      (SuiteRunner.test_unit_result(log) if @options["test"])
    ].compact)
    # Some names have the path of the checkout.
    result[:failed].map! { _1.gsub(@src, ".") }
    File.write(File.join(@out, "#{mode}.failures"), result[:failed].sort.map { "#{_1}\n" }.join)
    {**result, mode:, status:, log:, seconds:, nokogiri: names}
  end

  # Options and not SPEC_OPTS, which a suite that runs RSpec would inherit.
  def commands(json)
    options = "--order defined --no-color --format progress --format json --out #{json}"
    [@options["test"], ("rspec #{options} #{@options["rspec"]}" if @options["rspec"])].compact.join("; ")
  end

  def merge(results)
    {
      summary: ("finished" if results.all? { _1[:summary] }),
      total: results.sum { _1[:total].to_i },
      failed: results.flat_map { _1[:failed] }.to_set.to_a
    }
  end

  def spawn_suite(vars, commands, log)
    command = [*BUNDLE, "exec", "bash", "-c", commands]
    dir = File.join(@src, @options.fetch("dir", "."))
    pid = spawn(SuiteRunner.env(vars), *command, chdir: dir, out: log, err: [:child, :out], in: File::NULL,
      unsetenv_others: true, pgroup: true)
    waiter = Process.detach(pid)
    return waiter.value.exitstatus if waiter.join(TIMEOUT)
    Process.kill(:KILL, -pid)
    waiter.join
    "timeout"
  end

  def compare(base, facade)
    problems = [base, facade].reject { _1[:summary] }.map { "#{_1[:mode]}: #{SuiteRunner.summary_cell(_1)}" }
    problems << "baseline used #{base[:nokogiri].inspect}" unless base[:nokogiri] == ["nokogiri"]
    problems << "facade used #{facade[:nokogiri].inspect}" unless facade[:nokogiri] == ["lobzique"]
    if base[:summary] && facade[:summary]
      problems << "#{base[:total]} tests in the baseline, #{facade[:total]} on the facade" if base[:total] != facade[:total]
      new = facade[:failed] - base[:failed] - unstable
      problems.concat((new - known).map { "new failure: #{_1}" })
      problems.concat((known - new).map { "listed as known, but does not fail only on the facade: #{_1}" })
    end
    {name:, base:, facade:, known: known.size, problems:}
  end
end

jobs = [Etc.nprocessors / 2, 2].max
shard, shards = 1, 1
lock = false
OptionParser.new do |o|
  o.on("--jobs N", Integer) { jobs = _1 }
  o.on("--shard I/N", %r{\A\d+/\d+\z}) { |value| shard, shards = value.split("/").map(&:to_i) }
  o.on("--lock") { lock = true }
end.parse!

suites = YAML.safe_load_file(File.join(__dir__, "suites.yml")).fetch("suites")
names = ARGV.empty? ? suites.keys : ARGV
unknown = names - suites.keys
abort "not in suites.yml: #{unknown.join(", ")}" if unknown.any?
names = names.select.with_index { |_, i| i % shards == shard - 1 }

FileUtils.mkdir_p([TMP, LOCKS])
queue = Queue.new.tap { |q| names.each { q << _1 } }.close
output = Mutex.new
results = Array.new(jobs) do
  Thread.new do
    done = []
    while (name = queue.pop)
      result = Suite.new(name, suites.fetch(name)).run(lock:)
      output.synchronize { warn "#{result[:problems].empty? ? "ok  " : "FAIL"} #{name}" }
      done << result
    end
    done
  end
end.flat_map(&:value).sort_by { names.index(_1[:name]) }

puts "Nokogiri #{NOKOGIRI}, Ruby #{RUBY_VERSION}. Logs and failing test names are in tmp/gems/out."
puts
puts "| gem | tests | baseline failures | known facade failures | seconds | result |"
puts "|---|---:|---:|---:|---:|---|"
results.each do |result|
  base, facade = result.values_at(:base, :facade)
  seconds = [base, facade].compact.sum { _1[:seconds] }
  puts "| #{result[:name]} | #{base&.fetch(:total)} | #{base && base[:failed].size} | #{result[:known]} | #{seconds} | #{result[:problems].empty? ? "ok" : "FAIL"} |"
end
failed = results.reject { _1[:problems].empty? }
failed.each do |result|
  puts "", "#{result[:name]}:"
  result[:problems].each { puts "  #{_1}" }
end
exit 1 if failed.any?
