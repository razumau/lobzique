//! `XML::SAX::ParserContext`: a document to parse, and the parse.

use super::parser::{deliver, handler, PARSER};
use super::SAX;
use crate::support::{check_interrupts, check_string, string_bytes};
use crate::xml::input::{is_supported, read_io, unsupported, PieceDecoder, Pieces};
use crate::xml::node::utf8_string;
use lobzique_core::xml::SaxParser;
use magnus::{
    method, prelude::*, typed_data::Obj, value::Lazy, Error, RClass, RString, Ruby, TypedData,
    Value,
};
use std::cell::{Cell, RefCell};

static PARSER_CONTEXT: Lazy<RClass> = Lazy::new(|ruby| {
    let class = ruby
        .get_inner(&SAX)
        .define_class("ParserContext", ruby.class_object())
        .unwrap();
    class.undef_default_alloc_func();
    class
});

#[derive(TypedData)]
#[magnus(class = "Lobzique::XML::SAX::ParserContext", free_immediately)]
struct ParserContext {
    parser: RefCell<SaxParser>,
    label: Option<Vec<u8>>,
    source: Source,
    replaces_entities: Cell<bool>,
    /// Only the answer to `recovery`: a fatal error always ends the parse.
    recovers: Cell<bool>,
}

impl magnus::DataTypeFunctions for ParserContext {}

enum Source {
    String(Pieces),
    /// In the hidden instance variable `INPUT`
    Io {
        /// It was opened here.
        is_ours: bool,
    },
}

const INPUT: &str = "input";

/// `native_io(io, encoding)`
fn native_io(
    ruby: &Ruby,
    class: RClass,
    io: Value,
    encoding: Value,
) -> Result<Obj<ParserContext>, Error> {
    if !io.respond_to("read", false)? {
        let message = "argument expected to respond to :read";
        return Err(Error::new(ruby.exception_type_error(), message));
    }
    let context = create(ruby, class, Source::Io { is_ours: false }, encoding)?;
    context.ivar_set(INPUT, io)?;
    Ok(context)
}

/// `native_file(path, encoding)`
fn native_file(
    ruby: &Ruby,
    class: RClass,
    path: Value,
    encoding: Value,
) -> Result<Obj<ParserContext>, Error> {
    let context = create(ruby, class, Source::Io { is_ours: true }, encoding)?;
    let file = ruby
        .class_file()
        .funcall::<_, _, Value>("open", (path, "rb"));
    let file = file.map_err(|error| {
        if error.is_kind_of(ruby.exception_system_call_error()) {
            failed_to_create(ruby)
        } else {
            error
        }
    })?;
    context.ivar_set(INPUT, file)?;
    Ok(context)
}

/// `native_memory(string, encoding)`
fn native_memory(
    ruby: &Ruby,
    class: RClass,
    input: Value,
    encoding: Value,
) -> Result<Obj<ParserContext>, Error> {
    check_string(ruby, input)?;
    let bytes = string_bytes(RString::try_convert(input)?);
    if bytes.is_empty() {
        let message = "input string cannot be empty";
        return Err(Error::new(ruby.exception_runtime_error(), message));
    }
    create(ruby, class, Source::String(Pieces::new(bytes)), encoding)
}

fn failed_to_create(ruby: &Ruby) -> Error {
    let message = "failed to create xml sax parser context";
    Error::new(ruby.exception_runtime_error(), message)
}

fn create(
    ruby: &Ruby,
    class: RClass,
    source: Source,
    encoding: Value,
) -> Result<Obj<ParserContext>, Error> {
    let label = if encoding.is_nil() {
        None
    } else {
        if !encoding.is_kind_of(ruby.class_encoding()) {
            let message = "argument must be an Encoding object";
            return Err(Error::new(ruby.exception_type_error(), message));
        }
        let name: String = encoding.funcall("name", ())?;
        if !is_supported(ruby, &name)? {
            let file = ruby.qnil().as_value();
            return Err(unsupported(ruby, &name, Some(name.as_bytes()), file)?.into());
        }
        Some(name.into_bytes())
    };
    let context = ParserContext {
        parser: RefCell::default(),
        label,
        source,
        replaces_entities: Cell::new(false),
        recovers: Cell::new(false),
    };
    Ok(ruby.obj_wrap_as(context, class))
}

impl ParserContext {
    /// `f` can't reach Ruby (docs/architecture.md, "Memory model").
    fn with<T>(&self, f: impl FnOnce(&mut SaxParser) -> T + Send) -> T {
        f(&mut self.parser.borrow_mut())
    }
}

/// `parse_with(sax_parser)`
fn parse_with(ruby: &Ruby, rb_self: Obj<ParserContext>, parser: Value) -> Result<(), Error> {
    let class = ruby.get_inner(&PARSER);
    if !parser.is_kind_of(class) {
        let message = format!("argument must be a {}", class.inspect());
        return Err(Error::new(ruby.exception_arg_error(), message));
    }
    let replaces_entities = rb_self.replaces_entities.get();
    rb_self.with(|parser| {
        *parser = SaxParser::new();
        parser.set_replaces_entities(replaces_entities);
    });
    if let Source::String(pieces) = &rb_self.source {
        pieces.rewind();
    }
    let decoder = PieceDecoder::new(rb_self.label.clone());
    loop {
        if let Some(event) = rb_self.with(SaxParser::next_event) {
            deliver(ruby, parser, event)?;
        } else if rb_self.with(|parser| parser.needs_input()) {
            feed(ruby, rb_self, parser, &decoder)?;
        } else {
            break;
        }
    }
    let _: Value = handler(ruby, parser)?.funcall("end_document", ())?;
    Ok(())
}

fn feed(
    ruby: &Ruby,
    rb_self: Obj<ParserContext>,
    parser: Value,
    decoder: &PieceDecoder,
) -> Result<(), Error> {
    check_interrupts()?;
    let (bytes, is_last) = match rb_self.source {
        Source::String(ref pieces) => pieces.next(),
        Source::Io { is_ours } => {
            let io: Value = rb_self.ivar_get(INPUT)?;
            let bytes = read_or_warn(ruby, io, parser)?;
            let is_last = bytes.is_empty();
            if is_last && is_ours {
                let _: Value = io.funcall("close", ())?;
            }
            (bytes, is_last)
        }
    };
    let nil = ruby.qnil().as_value();
    // The label is supported, so there are no errors.
    let input = decoder.decode(ruby, rb_self, bytes, is_last, nil, ruby.ary_new())?;
    rb_self.with(move |parser| {
        if let Some(input) = input {
            parser.feed(input);
        }
        if is_last {
            parser.finish();
        }
    });
    Ok(())
}

/// As in Nokogiri, the input ends where the IO raises a `StandardError`, and
/// the handler gets a warning.
fn read_or_warn(ruby: &Ruby, io: Value, parser: Value) -> Result<Vec<u8>, Error> {
    let error = match read_io(io) {
        Err(error) if error.is_kind_of(ruby.exception_standard_error()) => error,
        result => return result,
    };
    let message = match error.value() {
        Some(exception) => exception.funcall::<_, _, Value>("message", ())?.to_string(),
        None => error.to_string(),
    };
    let message = utf8_string(ruby, format!("IO error: {message}"));
    let _: Value = handler(ruby, parser)?.funcall("warning", (message,))?;
    Ok(Vec::new())
}

fn replace_entities(rb_self: Obj<ParserContext>) -> bool {
    rb_self.replaces_entities.get()
}

fn set_replace_entities(rb_self: Obj<ParserContext>, value: Value) -> Value {
    let replaces_entities = value.to_bool();
    rb_self.replaces_entities.set(replaces_entities);
    rb_self.with(|parser| parser.set_replaces_entities(replaces_entities));
    value
}

fn recovery(rb_self: Obj<ParserContext>) -> bool {
    rb_self.recovers.get()
}

fn set_recovery(rb_self: Obj<ParserContext>, value: Value) -> Value {
    rb_self.recovers.set(value.to_bool());
    value
}

fn line(rb_self: Obj<ParserContext>) -> u64 {
    rb_self.with(SaxParser::position).0
}

fn column(rb_self: Obj<ParserContext>) -> u64 {
    rb_self.with(SaxParser::position).1
}

pub fn init(ruby: &Ruby) -> Result<(), Error> {
    let class = ruby.get_inner(&PARSER_CONTEXT);
    class.define_singleton_method("native_io", method!(native_io, 2))?;
    class.define_singleton_method("native_memory", method!(native_memory, 2))?;
    class.define_singleton_method("native_file", method!(native_file, 2))?;
    class.define_method("parse_with", method!(parse_with, 1))?;
    class.define_method("replace_entities=", method!(set_replace_entities, 1))?;
    class.define_method("replace_entities", method!(replace_entities, 0))?;
    class.define_method("recovery=", method!(set_recovery, 1))?;
    class.define_method("recovery", method!(recovery, 0))?;
    class.define_method("line", method!(line, 0))?;
    class.define_method("column", method!(column, 0))?;
    Ok(())
}
