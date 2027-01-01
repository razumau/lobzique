# frozen_string_literal: true

# Adapted from Nokogiri 1.20.0, lib/nokogiri/extension.rb (MIT, see
# LICENSE-NOKOGIRI.md). lobzique: loads lobzique in place of the native
# extension. Then it defines the constants that the extension of Nokogiri
# defines and lobzique does not.

require "lobzique"

module Nokogiri
  # lobzique: the libxml2 whose behavior lobzique reproduces (docs/architecture.md).
  # It makes VersionInfo#libxml2? and uses_gumbo? true, which Loofah reads.
  # Without them Loofah has no HTML5 classes, and it escapes attribute values
  # for the serializer of libxml2, as the vendor of lobzique does to match
  # Rails::HTML5.
  LIBXML_COMPILED_VERSION = "2.13.9"
  LIBXML_LOADED_VERSION = "21309"
  LIBXML_MEMORY_MANAGEMENT = "ruby"
  LIBXML_ICONV_ENABLED = false
  LIBXML_ZLIB_ENABLED = false
  LIBXML_HTTP_ENABLED = false
  PACKAGED_LIBRARIES = true
  PRECOMPILED_LIBRARIES = false
  LIBXML2_PATCHES = [].freeze

  # lobzique: the same methods and limits under Nokogiri's name (docs/departures.md)
  Gumbo = Html5ever
end
