# frozen_string_literal: true

# Adapted from Nokogiri 1.19.7, lib/nokogiri/extension.rb (MIT, see LICENSE-NOKOGIRI.md).

begin
  # A native gem has a binary per Ruby ABI
  RUBY_VERSION =~ /(\d+\.\d+)/
  require_relative "#{Regexp.last_match(1)}/lobzique"
rescue LoadError => e
  if e.message.include?("GLIBC")
    # lobzique: no installation guide to link to
    warn(<<~EOM)

      ERROR: It looks like you're trying to use lobzique as a precompiled native gem on a system
             with an unsupported version of glibc.

        #{e.message}

        If that's the case, then please install lobzique via the `ruby` platform gem:
            gem install lobzique --platform=ruby
        or:
            bundle config set force_ruby_platform true

    EOM
    raise e
  end

  # Not require_relative: the source gem compiles into its extension_dir,
  # which is on $LOAD_PATH but not next to this file.
  require "lobzique/lobzique"
end
