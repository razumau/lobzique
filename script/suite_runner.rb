# frozen_string_literal: true

# Checkouts and suite runs shared by script/{apps,gems,html4,rails}/run.rb.

require "bundler"
require "fileutils"
require "json"
require "rbconfig"

module SuiteRunner
  module_function

  # Drops the Bundler setup of the caller (`bundle exec`, an exported
  # BUNDLE_GEMFILE), which would make a checkout resolve our Gemfile. The Ruby
  # that runs this script goes first in PATH, so the .ruby-version files
  # of checkouts do not switch Rubies under shims.
  def env(vars)
    base = defined?(Bundler) ? Bundler.unbundled_env : ENV.to_h
    base.merge("PATH" => "#{RbConfig::CONFIG["bindir"]}:#{base["PATH"]}", **vars)
  end

  def run(vars, *cmd, chdir:)
    system(env(vars), *cmd, chdir:, unsetenv_others: true, exception: true)
  end

  # The ref is fetched into refs/pinned/<ref>. A checkout whose ref changed
  # or whose fetch failed fetches again. A checkout that has the ref does not.
  def checkout(vars, repo, ref, dir)
    pinned = "refs/pinned/#{ref}"
    FileUtils.mkdir_p(dir)
    run(vars, "git", "init", "-q", chdir: dir)
    unless system("git", "rev-parse", "-q", "--verify", "#{pinned}^{commit}", chdir: dir, out: File::NULL)
      run(vars, "git", "fetch", "-q", "--depth", "1", "https://github.com/#{repo}.git", "+#{ref}:#{pinned}", chdir: dir)
    end
    run(vars, "git", "checkout", "-q", "-f", pinned, chdir: dir)
  end

  # Returns the exit status. Minitest and RSpec exit 1 when tests fail,
  # so a crash shows as a missing summary.
  def run_suite(vars, cmd, chdir:, log:)
    system(env(vars), *cmd, chdir:, out: log, err: [:child, :out], unsetenv_others: true)
    $?.exitstatus
  end

  def read(log)
    File.read(log, encoding: "UTF-8").scrub
  end

  # minitest-reporters prints "N tests", not "N runs".
  def minitest_summary(log)
    read(log).scan(/^\d+ (?:runs|tests), .*$/).last
  end

  # Gemfile lines that put lobzique-nokogiri in place of nokogiri for every gem
  # in the lockfile that depends on it.
  def nokogiri_overrides(lock)
    dependents = Bundler::LockfileParser.new(lock).specs
      .select { |spec| spec.dependencies.any? { _1.name == "nokogiri" } }.map(&:name).uniq
    dependents.map { %(override "nokogiri", with: "lobzique-nokogiri", in: "#{_1}"\n) }.join
  end

  # The results of both are {summary:, total:, failed:}, with no summary for
  # a suite that did not finish.

  # Descriptions repeat within a file. Ids do not. A file that fails to load
  # leaves its examples out of the report, so that run did not finish either.
  def rspec_result(json)
    report = JSON.parse(File.read(json))
    failed = report["examples"].select { _1["status"] == "failed" }.map { "#{_1["id"]} #{_1["full_description"]}" }
    loaded = report.dig("summary", "errors_outside_of_examples_count").to_i.zero?
    {summary: (report["summary_line"] if loaded), total: report["examples"].size, failed:}
  rescue Errno::ENOENT, JSON::ParserError
    {summary: nil, total: nil, failed: []}
  end

  FAILED_TEST = Regexp.union(
    /^ *\d+\) (?:Failure|Error):\n(\S.*?)(?: \[[^\]\n]+\])?:$/, # Minitest
    /^(?:Failure|Error): (test.*\(.+?\))(?=[:\n])/, # test-unit
    /^ *(?:FAIL|ERROR) (\S+#test_.+?) \(\d/ # minitest-reporters
  )

  # A command can run several suites. A count of failures that differs from the
  # names found means that the names are in a format not known here.
  def test_unit_result(log)
    text = read(log).gsub(/\e\[[\d;]*m/, "")
    summaries = text.scan(/^(\d+) (?:runs|tests), \d+ assertions, (\d+) failures, (\d+) errors.*$/)
    failed = text.scan(FAILED_TEST).flatten.compact
    complete = summaries.any? && summaries.sum { |_, failures, errors| failures.to_i + errors.to_i } == failed.size
    {summary: ("#{summaries.size} suites" if complete), total: summaries.sum { _1.first.to_i }, failed: failed.uniq}
  end

  # result: {summary:, status:, log:}
  def summary_cell(result)
    result[:summary] || "no summary (exit #{result[:status]}), see #{result[:log]}"
  end

  # The failure lists of a suite that did not finish are incomplete.
  def count(names, *results)
    (results.all? { _1[:summary] }) ? names.size : "?"
  end
end
