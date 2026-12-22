# frozen_string_literal: true

require_relative "facade_helper"
require "stringio"

# Nokogiri's suite for XML::Reader as it is, on the facade. Its helper.rb is for
# its own bundle, so what the suite uses of it is defined here.
class Nokogiri::TestCase < Minitest::Test
  XML_FILE = File.join(FacadeSuite::FIXTURES, "nokogiri/files/staff.xml")
  SNUGGLES_FILE = File.join(FacadeSuite::FIXTURES, "nokogiri/files/snuggles.xml")

  def skip_unless_libxml2(*) = nil

  def refute_valgrind_errors = yield

  def refute_raises = yield
end
$LOAD_PATH.unshift(File.join(FacadeSuite::FIXTURES, "nokogiri"))
$LOADED_FEATURES << File.join(FacadeSuite::FIXTURES, "nokogiri/helper.rb")

FacadeSuite.load("nokogiri/xml/test_reader.rb")

whole = "the first read takes the whole input (docs/xml.md)"
FacadeSuite.leave_out(
  /TestReader#test_reader_blocking\z/ => whole,
  /TestReader#test_from_io_raising_a_non_standard_error_raises_it\z/ => whole,
  /TestReader#test_(outer_xml|inner_xml|namespaces|attribute_hash)_raises_a_non_standard_error_from_io\z/ => whole,
  /TestReader#test_broken_markup_(attribute_hash|namespaces)\z/ =>
    "libxml2 parses the whole element for its attributes; here an error is raised where the cursor meets it"
)
