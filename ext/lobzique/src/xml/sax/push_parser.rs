//! `XML::SAX::PushParser`: a parse of what the caller writes.

use super::parser::{deliver, handler};
use super::SAX;
use crate::support::{c_string, check_interrupts, string_bytes};
use crate::xml::input::PieceDecoder;
use crate::xml::node::utf8_string;
use crate::xml::parse::{wrap_error, HUGE, RECOVER};
use lobzique_core::xml::{ParseError, SaxEvent, SaxParser};
use magnus::{
    method, prelude::*, typed_data::Obj, value::Lazy, Error, RClass, RString, Ruby, StaticSymbol,
    TypedData, Value,
};
use std::cell::{Cell, RefCell};

const NOENT: i32 = 1 << 1;

static PUSH_PARSER: Lazy<RClass> = Lazy::new(|ruby| {
    ruby.get_inner(&SAX)
        .define_class("PushParser", ruby.class_object())
        .unwrap()
});

#[derive(Default, TypedData)]
#[magnus(class = "Lobzique::XML::SAX::PushParser", free_immediately)]
struct PushParser {
    parser: RefCell<SaxParser>,
    decoder: PieceDecoder,
    options: Cell<i32>,
    /// The error that ended the parse
    failure: RefCell<Option<ParseError>>,
    is_finished: Cell<bool>,
    is_initialized: Cell<bool>,
}

impl magnus::DataTypeFunctions for PushParser {}

impl PushParser {
    /// `f` can't reach Ruby (docs/architecture.md, "Memory model").
    fn with<T>(&self, f: impl FnOnce(&mut SaxParser) -> T + Send) -> T {
        f(&mut self.parser.borrow_mut())
    }
}

fn check_initialized(ruby: &Ruby, rb_self: Obj<PushParser>) -> Result<(), Error> {
    if rb_self.is_initialized.get() {
        return Ok(());
    }
    let message = format!(
        "Uninitialized {} struct (null data pointer)",
        rb_self.class().inspect()
    );
    Err(Error::new(ruby.exception_runtime_error(), message))
}

static SAX_PARSER: Lazy<StaticSymbol> = Lazy::new(|ruby| ruby.sym_new("@sax_parser"));
/// Hidden instance variable
const FILE_NAME: &str = "file_name";

/// `initialize_native(sax_parser, file_name)`. The parser is in `@sax_parser`.
fn initialize_native(
    ruby: &Ruby,
    rb_self: Obj<PushParser>,
    _parser: Value,
    file_name: Value,
) -> Result<Obj<PushParser>, Error> {
    if !file_name.is_nil() {
        rb_self.ivar_set(FILE_NAME, utf8_string(ruby, c_string(file_name)?))?;
    }
    rb_self.is_initialized.set(true);
    Ok(rb_self)
}

/// `native_write(chunk, is_last)`. Without `RECOVER` every write after a fatal
/// error raises it.
fn native_write(
    ruby: &Ruby,
    rb_self: Obj<PushParser>,
    chunk: Value,
    is_last: Value,
) -> Result<Obj<PushParser>, Error> {
    check_initialized(ruby, rb_self)?;
    let bytes = if chunk.is_nil() {
        Vec::new()
    } else {
        string_bytes(RString::try_convert(chunk)?)
    };
    let is_last = is_last.is_kind_of(ruby.class_true_class());
    let had_failed = rb_self.failure.borrow().is_some();
    if !rb_self.is_finished.get() {
        if !had_failed {
            feed(ruby, rb_self, bytes, is_last)?;
            deliver_events(ruby, rb_self)?;
        }
        if is_last {
            rb_self.is_finished.set(true);
            if !had_failed || recovers(rb_self) {
                let parser: Value = rb_self.ivar_get(ruby.get_inner(&SAX_PARSER))?;
                let _: Value = handler(ruby, parser)?.funcall("end_document", ())?;
            }
        }
    }
    let failure = rb_self.failure.borrow().clone();
    match failure {
        Some(error) if !recovers(rb_self) => {
            Err(wrap_error(ruby, &error, rb_self.ivar_get(FILE_NAME)?)?.into())
        }
        _ => Ok(rb_self),
    }
}

fn feed(ruby: &Ruby, rb_self: Obj<PushParser>, bytes: Vec<u8>, is_last: bool) -> Result<(), Error> {
    check_interrupts()?;
    let nil = ruby.qnil().as_value();
    // No encoding is named, so there are no errors.
    let input = rb_self
        .decoder
        .decode(ruby, rb_self, bytes, is_last, nil, ruby.ary_new())?;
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

fn deliver_events(ruby: &Ruby, rb_self: Obj<PushParser>) -> Result<(), Error> {
    while let Some(event) = rb_self.with(SaxParser::next_event) {
        match &event {
            SaxEvent::Error(error) if error.is_fatal() => {
                *rb_self.failure.borrow_mut() = Some(error.clone());
            }
            _ => {}
        }
        let parser: Value = rb_self.ivar_get(ruby.get_inner(&SAX_PARSER))?;
        deliver(ruby, parser, event)?;
    }
    Ok(())
}

fn recovers(rb_self: Obj<PushParser>) -> bool {
    rb_self.options.get() & RECOVER != 0
}

fn options(ruby: &Ruby, rb_self: Obj<PushParser>) -> Result<i32, Error> {
    check_initialized(ruby, rb_self)?;
    Ok(rb_self.options.get())
}

fn set_options(ruby: &Ruby, rb_self: Obj<PushParser>, options: i32) -> Result<(), Error> {
    check_initialized(ruby, rb_self)?;
    rb_self.options.set(options);
    rb_self.with(|parser| {
        parser.set_huge(options & HUGE != 0);
        parser.set_replaces_entities(options & NOENT != 0);
    });
    Ok(())
}

fn replace_entities(ruby: &Ruby, rb_self: Obj<PushParser>) -> Result<bool, Error> {
    Ok(options(ruby, rb_self)? & NOENT != 0)
}

fn set_replace_entities(
    ruby: &Ruby,
    rb_self: Obj<PushParser>,
    value: Value,
) -> Result<Value, Error> {
    let others = rb_self.options.get() & !NOENT;
    let option = if value.to_bool() { NOENT } else { 0 };
    set_options(ruby, rb_self, others | option)?;
    Ok(value)
}

pub fn init(ruby: &Ruby) -> Result<(), Error> {
    let class = ruby.get_inner(&PUSH_PARSER);
    class.define_alloc_func::<PushParser>();
    class.define_method("options", method!(options, 0))?;
    class.define_method("options=", method!(set_options, 1))?;
    class.define_method("replace_entities", method!(replace_entities, 0))?;
    class.define_method("replace_entities=", method!(set_replace_entities, 1))?;
    class.define_private_method("initialize_native", method!(initialize_native, 2))?;
    class.define_private_method("native_write", method!(native_write, 2))?;
    Ok(())
}
