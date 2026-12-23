# frozen_string_literal: true

# The helper.rb of Nokogiri's suites is for its own bundle, so what the suites
# here use of it is defined here.
class Nokogiri::TestCase < Minitest::Test
  XML_FILE = File.join(FacadeSuite::FIXTURES, "nokogiri/files/staff.xml")
  SNUGGLES_FILE = File.join(FacadeSuite::FIXTURES, "nokogiri/files/snuggles.xml")

  def skip_unless_libxml2(*) = nil

  def refute_valgrind_errors = yield

  def refute_raises = yield
end
$LOAD_PATH.unshift(File.join(FacadeSuite::FIXTURES, "nokogiri"))
$LOADED_FEATURES << File.join(FacadeSuite::FIXTURES, "nokogiri/helper.rb")
