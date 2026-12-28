# frozen_string_literal: true

module Lobzique
  # The nokogiri facade defines its own first (docs/architecture.md, "Seams and facade").
  VERSION = "0.2.0" unless const_defined?(:VERSION, false)
end
