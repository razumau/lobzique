# frozen_string_literal: true

require_relative "facade_helper"
require_relative "nokogiri_helper"

# Nokogiri's suites for Builder and namespaces as they are, on the facade.
%w[xml/test_builder xml/test_namespace html4/test_builder html5/test_builder].each { FacadeSuite.load("nokogiri/#{_1}.rb") }
Dir[File.join(FacadeSuite::FIXTURES, "nokogiri/namespaces/*.rb")].sort.each { require _1 }

FacadeSuite.leave_out(
  /TestNamespace#test_namespace_is_in_node_cache\z/ => "the node cache isn't an instance variable",
  /TestNamespacesInParsedDoc#test_namespaces_under_memory_pressure_issue1155\z/ =>
    "XPath's namespace axis (docs/architecture.md)"
)
