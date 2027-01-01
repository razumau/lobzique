# frozen_string_literal: true

# lobzique's own (docs/architecture.md, "The nokogiri facade"). No gem in the
# bundle is named nokogiri, so Bundler's Kernel#gem raises for it, and that of
# RubyGems would activate the real one. This answers with Nokogiri::VERSION.

module Nokogiri
  module Facade
    module KernelGem
      private

      def gem(name, *requirements)
        dependency = name.is_a?(Gem::Dependency) ? name : nil
        return super unless (dependency ? dependency.name : name) == "nokogiri"

        # Bundler ignores options too.
        requirements.pop if requirements.last.is_a?(Hash)
        dependency ||= Gem::Dependency.new(name, *requirements)
        return true if dependency.requirement.satisfied_by?(Gem::Version.new(Nokogiri::VERSION))

        error = Gem::LoadError.new("can't activate #{dependency}, lobzique-nokogiri is in its place as nokogiri-#{Nokogiri::VERSION}")
        error.name = dependency.name
        error.requirement = dependency.requirement
        raise error
      end
    end

    # Bundler defines Kernel.gem next to Kernel#gem.
    ::Kernel.prepend(KernelGem)
    ::Kernel.singleton_class.prepend(KernelGem)
  end
end
