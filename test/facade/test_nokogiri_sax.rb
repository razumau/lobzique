# frozen_string_literal: true

require_relative "facade_helper"
require "stringio"
require "tempfile"
require_relative "nokogiri_helper"

# Nokogiri's suites for XML::SAX as they are, on the facade.
%w[document_error parser parser_context parser_text push_parser].each do |name|
  FacadeSuite.load("nokogiri/xml/sax/test_#{name}.rb")
end

fatal = "a fatal error ends the parse, with recovery too"
FacadeSuite.leave_out(
  /Parser::error handling#test_\d+_recovers when `recovery` is true\z/ => fatal,
  /Parser::entities::undeclared entities#test_\d+_calls #references when replace_entities=false\z/ => fatal,
  /PushParser#test_\d+_test_broken_encoding\z/ => fatal,
  /Parser::entities::local external entities#test_\d+_resolves local external entities/ => "nothing external is ever loaded",
  /Parser::entity expansion#test_\d+_.*\bexternal (parameter )?entity\b/ => "nothing external is ever loaded",
  /Parser#test_\d+_handles large CDATA\z/ => "libxml2 allows 10 MB in a section; here there is no limit",
  /Parser#test_\d+_handles parser warnings\z/ => "relative namespace URIs get no warning"
)
