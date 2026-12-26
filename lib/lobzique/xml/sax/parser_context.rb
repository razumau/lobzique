# frozen_string_literal: true

# Adapted from Nokogiri 1.19.7, lib/nokogiri/xml/sax/parser_context.rb (MIT, see LICENSE-NOKOGIRI.md).

module Lobzique
  module XML
    module SAX
      # The input of a Parser and the state of its parse. The block of
      # Parser#parse gets it.
      class ParserContext
        class << self
          # +encoding+ is an Encoding or the name of one. Without it the document
          # tells its encoding.
          def new(input, encoding = nil)
            if [:read, :close].all? { |x| input.respond_to?(x) }
              io(input, encoding)
            else
              memory(input, encoding)
            end
          end

          def io(input, encoding = nil)
            native_io(input, resolve_encoding(encoding))
          end

          def memory(input, encoding = nil)
            native_memory(input, resolve_encoding(encoding))
          end

          def file(input, encoding = nil)
            native_file(input, resolve_encoding(encoding))
          end

          private def resolve_encoding(encoding)
            case encoding
            when Encoding
              encoding

            when nil
              nil # totally fine, parser will guess encoding

            when Integer
              warn("Passing an integer to #{self}.io is deprecated. Use an Encoding object instead. This will become an error in a future release.", uplevel: 2, category: :deprecated)

              return nil if encoding == Parser::ENCODINGS["NONE"]

              encoding = Parser::REVERSE_ENCODINGS[encoding]
              raise ArgumentError, "Invalid libxml2 encoding id #{encoding}" if encoding.nil?
              Encoding.find(encoding)

            when String
              Encoding.find(encoding)

            else
              raise ArgumentError, "Cannot resolve #{encoding.inspect} to an Encoding"
            end
          end
        end
      end
    end
  end
end
