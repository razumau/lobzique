# frozen_string_literal: true

require_relative "facade_helper"
require_relative "nokogiri_helper"

# Nokogiri's suite for canonicalize as it is, on the facade.
FacadeSuite.load("nokogiri/xml/test_c14n.rb")

FacadeSuite.leave_out(
  /TestC14N#test_exclude_block_params\z/ => "libxml2 asks the block about some nodes twice"
)
