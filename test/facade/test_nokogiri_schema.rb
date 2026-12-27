# frozen_string_literal: true

require_relative "facade_helper"
require "tempfile"
require_relative "nokogiri_helper"

# Nokogiri's suite for XML::Schema as it is, on the facade.
FacadeSuite.load("nokogiri/xml/test_schema.rb")

FacadeSuite.leave_out(
  /#test_\d+_invalid_schema_do_not_raise_exceptions\z/ =>
    "libxml2 takes a schema that breaks cos-element-consistent, lobzique raises",
  /#test_\d+_\.from_document accepts a node, but warns about it\z/ =>
    "the warning needs ruby -w; test/xml/test_schema.rb checks it"
)
