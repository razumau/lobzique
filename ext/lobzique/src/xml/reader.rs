//! `XML::Reader`. The cursor is in the core. The input is read as the cursor
//! needs it.

use super::input::{read_io, PieceDecoder, Pieces};
use super::node::{optional_c_string, utf8_string};
use super::parse::{aggregate, append_errors, parse_options};
use crate::support::{c_string, call_initialize, check_interrupts, string_bytes};
use crate::XML;
use lobzique_core::xml::{self, ParseError};
use magnus::{
    function, method, prelude::*, scan_args::scan_args, typed_data::Obj, value::Lazy, Error,
    RArray, RClass, RHash, RString, Ruby, StaticSymbol, TypedData, Value,
};
use std::cell::RefCell;

static READER: Lazy<RClass> = Lazy::new(|ruby| {
    let class = ruby
        .get_inner(&XML)
        .define_class("Reader", ruby.class_object())
        .unwrap();
    class.undef_default_alloc_func();
    class
});

static ENCODING: Lazy<StaticSymbol> = Lazy::new(|ruby| ruby.sym_new("@encoding"));

#[derive(TypedData)]
#[magnus(class = "Lobzique::XML::Reader", free_immediately)]
struct Reader {
    cursor: RefCell<xml::Reader>,
    decoder: PieceDecoder,
    source: Source,
}

enum Source {
    String(Pieces),
    /// In `@source`
    Io,
}

impl magnus::DataTypeFunctions for Reader {}

/// `from_memory(string, url = nil, encoding = nil, options = 0)`
fn from_memory(ruby: &Ruby, args: &[Value]) -> Result<Obj<Reader>, Error> {
    create(ruby, args, false)
}

/// `from_io(io, url = nil, encoding = nil, options = 0)`
fn from_io(ruby: &Ruby, args: &[Value]) -> Result<Obj<Reader>, Error> {
    create(ruby, args, true)
}

fn create(ruby: &Ruby, args: &[Value], reads_io: bool) -> Result<Obj<Reader>, Error> {
    let args =
        scan_args::<(Value,), (Option<Value>, Option<Value>, Option<Value>), (), (), (), ()>(args)?;
    let source = args.required.0;
    if !source.to_bool() {
        let message = if reads_io {
            "io cannot be nil"
        } else {
            "string cannot be nil"
        };
        return Err(Error::new(ruby.exception_arg_error(), message));
    }
    let nil = ruby.qnil().as_value();
    let (url, encoding, options) = args.optional;
    let url = url.unwrap_or(nil);
    let encoding = encoding.unwrap_or(nil);
    let base = optional_c_string(url)?.map(|url| String::from_utf8_lossy(&url).into_owned());
    let label = optional_c_string(encoding)?;
    let options = options.filter(|options| options.to_bool());
    let options = options.map(i32::try_convert).transpose()?.unwrap_or(0);
    let input = if reads_io {
        Source::Io
    } else {
        Source::String(Pieces::new(string_bytes(RString::try_convert(source)?)))
    };
    let reader = ruby.obj_wrap(Reader {
        cursor: RefCell::new(xml::Reader::in_pieces(parse_options(options), base)),
        decoder: PieceDecoder::new(label),
        source: input,
    });
    reader.ivar_set("@url", url)?;
    call_initialize(reader.as_value(), &[source, url, encoding])?;
    Ok(reader)
}

impl Reader {
    /// What the cursor answers.
    /// `answer` can't reach Ruby (docs/architecture.md, "Memory model").
    fn with<T>(
        &self,
        ruby: &Ruby,
        answer: impl FnOnce(&mut xml::Reader) -> T + Send,
    ) -> Result<T, Error> {
        let mut cursor = self.cursor.try_borrow_mut().map_err(|_| {
            Error::new(
                ruby.exception_runtime_error(),
                "reader is in use by a native call",
            )
        })?;
        Ok(answer(&mut cursor))
    }

    fn string(
        &self,
        ruby: &Ruby,
        answer: impl FnOnce(&xml::Reader) -> Option<String> + Send,
    ) -> Result<Option<RString>, Error> {
        let string = self.with(ruby, |cursor| answer(cursor))?;
        Ok(string.map(|string| utf8_string(ruby, string)))
    }
}

/// Gives the cursor the next piece of the input.
fn feed(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<(), Error> {
    check_interrupts()?;
    let (bytes, is_last) = match &rb_self.source {
        Source::String(pieces) => pieces.next(),
        Source::Io => {
            let bytes = read_io(rb_self.ivar_get("@source")?)?;
            let is_last = bytes.is_empty();
            (bytes, is_last)
        }
    };
    let url = rb_self.ivar_get("@url")?;
    let input = rb_self
        .decoder
        .decode(ruby, rb_self, bytes, is_last, url, errors(rb_self)?)?;
    rb_self.with(ruby, move |cursor| {
        if let Some(input) = input {
            cursor.feed(input);
        }
        if is_last {
            cursor.finish();
        }
    })
}

fn errors(rb_self: Obj<Reader>) -> Result<RArray, Error> {
    rb_self.funcall("errors", ())
}

/// Moves the new errors of the cursor to the Ruby object.
fn collect_errors(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<(), Error> {
    let found: Vec<ParseError> = rb_self.with(ruby, xml::Reader::take_errors)?;
    if found.is_empty() {
        return Ok(());
    }
    append_errors(ruby, errors(rb_self)?, &found, rb_self.ivar_get("@url")?)
}

fn failure(ruby: &Ruby, errors: RArray) -> Error {
    if errors.is_empty() {
        return Error::new(ruby.exception_runtime_error(), "Error pulling: -1");
    }
    aggregate(ruby, errors).unwrap_or_else(|error| error)
}

fn read(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<Option<Obj<Reader>>, Error> {
    let found = loop {
        let found = rb_self.with(ruby, xml::Reader::read)?;
        if !rb_self.with(ruby, |cursor| cursor.needs_input())? {
            break found;
        }
        feed(ruby, rb_self)?;
    };
    collect_errors(ruby, rb_self)?;
    let encoding: Value = rb_self.ivar_get(ruby.get_inner(&ENCODING))?;
    if encoding.is_nil() {
        let declared = rb_self.string(ruby, |cursor| cursor.encoding().map(str::to_owned))?;
        let encoding = declared.unwrap_or_else(|| utf8_string(ruby, "UTF-8"));
        rb_self.ivar_set("@encoding", encoding)?;
    }
    match found {
        Ok(true) => Ok(Some(rb_self)),
        Ok(false) => Ok(None),
        Err(xml::ReadFailed) => Err(failure(ruby, errors(rb_self)?)),
    }
}

/// Reads ahead for the content of the current element, a chunk at a time, so that
/// Ruby can handle interrupts.
fn look_ahead(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<(), Error> {
    loop {
        if rb_self.with(ruby, xml::Reader::look_ahead)? {
            check_interrupts()?;
        } else if rb_self.with(ruby, |cursor| cursor.needs_input_ahead())? {
            feed(ruby, rb_self)?;
        } else {
            return Ok(());
        }
    }
}

fn outer_xml(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<Option<RString>, Error> {
    look_ahead(ruby, rb_self)?;
    let markup = rb_self.with(ruby, xml::Reader::outer_xml)?;
    collect_errors(ruby, rb_self)?;
    match markup {
        Ok(markup) => Ok(markup.map(|markup| utf8_string(ruby, markup))),
        Err(xml::ReadFailed) => Err(failure(ruby, errors(rb_self)?)),
    }
}

/// `nil` if the content is not well-formed, as in Nokogiri.
fn inner_xml(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<Option<RString>, Error> {
    look_ahead(ruby, rb_self)?;
    let markup = rb_self.with(ruby, xml::Reader::inner_xml)?;
    collect_errors(ruby, rb_self)?;
    let markup = markup.ok().flatten();
    Ok(markup.map(|markup| utf8_string(ruby, markup)))
}

fn attribute(ruby: &Ruby, rb_self: Obj<Reader>, name: Value) -> Result<Option<RString>, Error> {
    if name.is_nil() {
        return Ok(None);
    }
    let Ok(name) = String::from_utf8(c_string(name)?) else {
        return Ok(None);
    };
    rb_self.string(ruby, move |cursor| {
        cursor.attribute(&name).map(str::to_owned)
    })
}

fn attribute_at(ruby: &Ruby, rb_self: Obj<Reader>, index: Value) -> Result<Option<RString>, Error> {
    if index.is_nil() {
        return Ok(None);
    }
    let index: i32 = ruby
        .module_kernel()
        .funcall::<_, _, Value>("Integer", (index,))
        .and_then(i32::try_convert)?;
    // libxml2 reads a negative one as 0.
    let index = usize::try_from(index).unwrap_or(0);
    rb_self.string(ruby, move |cursor| {
        cursor.attribute_at(index).map(str::to_owned)
    })
}

fn attribute_hash(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<RHash, Error> {
    let attributes = rb_self.with(ruby, |cursor| {
        let owned = |(name, value): (&str, &str)| (name.to_owned(), value.to_owned());
        cursor.attributes().map(owned).collect::<Vec<_>>()
    })?;
    hash(ruby, attributes)
}

fn namespaces(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<RHash, Error> {
    let namespaces = rb_self.with(ruby, |cursor| {
        let owned = |(prefix, href): (Option<&str>, &str)| {
            let name = prefix.map_or("xmlns".to_owned(), |prefix| format!("xmlns:{prefix}"));
            (name, href.to_owned())
        };
        cursor.namespaces().map(owned).collect::<Vec<_>>()
    })?;
    hash(ruby, namespaces)
}

fn hash(ruby: &Ruby, pairs: Vec<(String, String)>) -> Result<RHash, Error> {
    let hash = ruby.hash_new();
    for (key, value) in pairs {
        hash.aset(utf8_string(ruby, key), utf8_string(ruby, value))?;
    }
    Ok(hash)
}

fn attribute_count(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<usize, Error> {
    rb_self.with(ruby, |cursor| cursor.attribute_count())
}

fn has_attributes(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<bool, Error> {
    rb_self.with(ruby, |cursor| cursor.has_attributes())
}

fn has_value(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<bool, Error> {
    rb_self.with(ruby, |cursor| cursor.has_value())
}

fn is_empty_element(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<bool, Error> {
    rb_self.with(ruby, |cursor| cursor.is_empty_element())
}

/// Always `false`, as in libxml2.
fn is_default(_rb_self: Obj<Reader>) -> bool {
    false
}

fn depth(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<usize, Error> {
    rb_self.with(ruby, |cursor| cursor.depth())
}

fn node_type(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<i32, Error> {
    rb_self.with(ruby, |cursor| cursor.node_type() as i32)
}

fn state(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<i32, Error> {
    rb_self.with(ruby, |cursor| cursor.state() as i32)
}

fn name(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<Option<RString>, Error> {
    rb_self.string(ruby, xml::Reader::name)
}

fn local_name(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<Option<RString>, Error> {
    rb_self.string(ruby, |cursor| cursor.local_name().map(str::to_owned))
}

fn prefix(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<Option<RString>, Error> {
    rb_self.string(ruby, |cursor| cursor.prefix().map(str::to_owned))
}

fn namespace_uri(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<Option<RString>, Error> {
    rb_self.string(ruby, |cursor| cursor.namespace_uri().map(str::to_owned))
}

fn value(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<Option<RString>, Error> {
    rb_self.string(ruby, |cursor| cursor.value().map(str::to_owned))
}

fn lang(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<Option<RString>, Error> {
    rb_self.string(ruby, |cursor| cursor.lang().map(str::to_owned))
}

fn base_uri(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<Option<RString>, Error> {
    rb_self.string(ruby, xml::Reader::base_uri)
}

fn xml_version(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<Option<RString>, Error> {
    rb_self.string(ruby, |cursor| cursor.version().map(str::to_owned))
}

fn encoding(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<Value, Error> {
    rb_self.ivar_get(ruby.get_inner(&ENCODING))
}

pub fn init(ruby: &Ruby) -> Result<(), Error> {
    let class = ruby.get_inner(&READER);
    class.define_singleton_method("from_memory", function!(from_memory, -1))?;
    class.define_singleton_method("from_io", function!(from_io, -1))?;
    class.define_method("attribute", method!(attribute, 1))?;
    class.define_method("attribute_at", method!(attribute_at, 1))?;
    class.define_method("attribute_count", method!(attribute_count, 0))?;
    class.define_method("attribute_hash", method!(attribute_hash, 0))?;
    class.define_method("attributes?", method!(has_attributes, 0))?;
    class.define_method("base_uri", method!(base_uri, 0))?;
    class.define_method("default?", method!(is_default, 0))?;
    class.define_method("depth", method!(depth, 0))?;
    class.define_method("empty_element?", method!(is_empty_element, 0))?;
    class.define_method("encoding", method!(encoding, 0))?;
    class.define_method("inner_xml", method!(inner_xml, 0))?;
    class.define_method("lang", method!(lang, 0))?;
    class.define_method("local_name", method!(local_name, 0))?;
    class.define_method("name", method!(name, 0))?;
    class.define_method("namespace_uri", method!(namespace_uri, 0))?;
    class.define_method("namespaces", method!(namespaces, 0))?;
    class.define_method("node_type", method!(node_type, 0))?;
    class.define_method("outer_xml", method!(outer_xml, 0))?;
    class.define_method("prefix", method!(prefix, 0))?;
    class.define_method("read", method!(read, 0))?;
    class.define_method("state", method!(state, 0))?;
    class.define_method("value", method!(value, 0))?;
    class.define_method("value?", method!(has_value, 0))?;
    class.define_method("xml_version", method!(xml_version, 0))?;
    Ok(())
}
