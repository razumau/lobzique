# frozen_string_literal: true

# The nokogiri facade (docs/architecture.md, "Seams and facade"): lobzique under Nokogiri's
# name. Bundler overrides put it in place of the nokogiri gem.
# The version is read, not required: Bundler evaluates this before an app requires nokogiri.

version = File.read(File.expand_path("../lib/lobzique/version.rb", __dir__))[/VERSION = "(.+?)"/, 1]

Gem::Specification.new do |spec|
  spec.name = "lobzique-nokogiri"
  spec.version = version
  spec.authors = ["Jury Razumau"]
  spec.email = ["mail@razumau.net"]

  spec.summary = "lobzique as Nokogiri, for apps that need Nokogiri for HTML and XML"
  spec.homepage = "https://github.com/razumau/lobzique"
  spec.license = "MIT"
  spec.required_ruby_version = ">= 3.3"
  spec.metadata["allowed_push_host"] = "https://rubygems.org"
  spec.metadata["homepage_uri"] = spec.homepage
  spec.metadata["source_code_uri"] = "https://github.com/razumau/lobzique/tree/main/facade"
  spec.metadata["changelog_uri"] = "https://github.com/razumau/lobzique/blob/main/CHANGELOG.md"
  spec.metadata["rubygems_mfa_required"] = "true"

  spec.files = Dir.glob(%w[lib/**/*.rb README.md LICENSE.txt LICENSE-NOKOGIRI.md], base: __dir__)
  spec.require_paths = ["lib"]
  spec.add_dependency "lobzique", version
end
