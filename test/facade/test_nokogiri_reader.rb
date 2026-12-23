# frozen_string_literal: true

require_relative "facade_helper"
require "stringio"
require_relative "nokogiri_helper"

# Nokogiri's suite for XML::Reader as it is, on the facade.
FacadeSuite.load("nokogiri/xml/test_reader.rb")

whole = "the first read takes the whole input (docs/xml.md)"
FacadeSuite.leave_out(
  /TestReader#test_reader_blocking\z/ => whole,
  /TestReader#test_from_io_raising_a_non_standard_error_raises_it\z/ => whole,
  /TestReader#test_(outer_xml|inner_xml|namespaces|attribute_hash)_raises_a_non_standard_error_from_io\z/ => whole,
  /TestReader#test_broken_markup_(attribute_hash|namespaces)\z/ =>
    "libxml2 parses the whole element for its attributes; here an error is raised where the cursor meets it"
)
