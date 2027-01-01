# frozen_string_literal: true

# run.rb loads this into every Ruby process of a suite, to learn which Nokogiri
# the suite used, if any.
at_exit do
  if defined?(::Nokogiri::XML)
    name = (defined?(::Lobzique) && ::Nokogiri.equal?(::Lobzique)) ? "lobzique" : "nokogiri"
    File.write(ENV.fetch("SUITE_NOKOGIRI_LOG"), "#{name}\n", mode: "a")
  end
end
