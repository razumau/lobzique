//! `XML::Reader`. The cursor is in the core. The input is read, whole, at the
//! first `read`.

use super::node::{optional_c_string, utf8_string};
use super::parse::{aggregate, append_errors, decode_input, parse_options};
use crate::support::{c_string, call_initialize, check_interrupts, string_bytes};
use crate::XML;
use lobzique_core::xml::{self, ParseError};
use magnus::{
    function, method, prelude::*, scan_args::scan_args, typed_data::Obj, value::Lazy, Error,
    RArray, RClass, RHash, RString, Ruby, TypedData, Value,
};
use std::cell::{Cell, RefCell};

static READER: Lazy<RClass> = Lazy::new(|ruby| {
    let class = ruby
        .get_inner(&XML)
        .define_class("Reader", ruby.class_object())
        .unwrap();
    class.undef_default_alloc_func();
    class
});

#[derive(TypedData)]
#[magnus(class = "Lobzique::XML::Reader", free_immediately)]
struct Reader {
    /// `None` until the first `read`
    cursor: RefCell<Option<xml::Reader>>,
    options: i32,
    reads_io: bool,
    /// What a string source held when the reader was made. The caller can change
    /// it later.
    text: Cell<Vec<u8>>,
}

impl magnus::DataTypeFunctions for Reader {}

const READ_SIZE: usize = 1 << 16;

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
    optional_c_string(url)?;
    optional_c_string(encoding)?;
    let options = options.filter(|options| options.to_bool());
    let options = options.map(i32::try_convert).transpose()?.unwrap_or(0);
    let text = if reads_io {
        Vec::new()
    } else {
        string_bytes(RString::try_convert(source)?)
    };
    let reader = ruby.obj_wrap(Reader {
        cursor: RefCell::new(None),
        options,
        reads_io,
        text: Cell::new(text),
    });
    reader.ivar_set("@url", url)?;
    call_initialize(reader.as_value(), &[source, url, encoding])?;
    Ok(reader)
}

impl Reader {
    /// What the cursor answers. `None` before the first `read`.
    /// `answer` can't reach Ruby (ARCHITECTURE.md, "Memory model").
    fn with<T>(
        &self,
        ruby: &Ruby,
        answer: impl FnOnce(&mut xml::Reader) -> T + Send,
    ) -> Result<Option<T>, Error> {
        let mut cursor = self.cursor.try_borrow_mut().map_err(|_| {
            Error::new(
                ruby.exception_runtime_error(),
                "reader is in use by a native call",
            )
        })?;
        Ok(cursor.as_mut().map(answer))
    }

    fn string(
        &self,
        ruby: &Ruby,
        answer: impl FnOnce(&xml::Reader) -> Option<String> + Send,
    ) -> Result<Option<RString>, Error> {
        let string = self.with(ruby, |cursor| answer(cursor))?.flatten();
        Ok(string.map(|string| utf8_string(ruby, string)))
    }
}

/// Reads and decodes the input, unless that is done.
fn open(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<(), Error> {
    if rb_self.with(ruby, |_| ())?.is_some() {
        return Ok(());
    }
    let mut text = rb_self.text.take();
    if rb_self.reads_io {
        let io: Value = rb_self.ivar_get("@source")?;
        while let Some(chunk) = io.funcall::<_, _, Option<RString>>("read", (READ_SIZE,))? {
            if chunk.is_empty() {
                break;
            }
            text.extend(string_bytes(chunk));
        }
    }
    let errors = errors(rb_self)?;
    let url: Value = rb_self.ivar_get("@url")?;
    let encoding = optional_c_string(rb_self.ivar_get("@encoding")?)?;
    let (input, _) = decode_input(ruby, &text, encoding.as_deref(), url, errors)?;
    let url = optional_c_string(url)?.map(|url| String::from_utf8_lossy(&url).into_owned());
    let cursor = xml::Reader::new(input, parse_options(rb_self.options), url);
    // Another thread may have opened it meanwhile.
    rb_self.cursor.borrow_mut().get_or_insert(cursor);
    Ok(())
}

fn errors(rb_self: Obj<Reader>) -> Result<RArray, Error> {
    rb_self.funcall("errors", ())
}

/// Moves the new errors of the cursor to the Ruby object.
fn collect_errors(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<(), Error> {
    let found: Vec<ParseError> = rb_self
        .with(ruby, xml::Reader::take_errors)?
        .unwrap_or_default();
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
    open(ruby, rb_self)?;
    let found = rb_self.with(ruby, xml::Reader::read)?;
    collect_errors(ruby, rb_self)?;
    let encoding: Value = rb_self.ivar_get("@encoding")?;
    if encoding.is_nil() {
        let declared = rb_self.string(ruby, |cursor| cursor.encoding().map(str::to_owned))?;
        let encoding = declared.unwrap_or_else(|| utf8_string(ruby, "UTF-8"));
        rb_self.ivar_set("@encoding", encoding)?;
    }
    match found.expect("the reader is open") {
        Ok(true) => Ok(Some(rb_self)),
        Ok(false) => Ok(None),
        Err(xml::ReadFailed) => Err(failure(ruby, errors(rb_self)?)),
    }
}

/// Reads ahead for the content of the current element, a chunk at a time, so that
/// Ruby can handle interrupts.
fn look_ahead(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<(), Error> {
    while rb_self
        .with(ruby, xml::Reader::look_ahead)?
        .unwrap_or(false)
    {
        check_interrupts()?;
    }
    Ok(())
}

fn outer_xml(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<Option<RString>, Error> {
    look_ahead(ruby, rb_self)?;
    let markup = rb_self.with(ruby, xml::Reader::outer_xml)?;
    collect_errors(ruby, rb_self)?;
    match markup {
        None => Ok(None),
        Some(Ok(markup)) => Ok(markup.map(|markup| utf8_string(ruby, markup))),
        Some(Err(xml::ReadFailed)) => Err(failure(ruby, errors(rb_self)?)),
    }
}

/// `nil` if the content is not well-formed, as in Nokogiri.
fn inner_xml(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<Option<RString>, Error> {
    look_ahead(ruby, rb_self)?;
    let markup = rb_self.with(ruby, xml::Reader::inner_xml)?;
    collect_errors(ruby, rb_self)?;
    let markup = markup.and_then(Result::ok).flatten();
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

fn hash(ruby: &Ruby, pairs: Option<Vec<(String, String)>>) -> Result<RHash, Error> {
    let hash = ruby.hash_new();
    for (key, value) in pairs.unwrap_or_default() {
        hash.aset(utf8_string(ruby, key), utf8_string(ruby, value))?;
    }
    Ok(hash)
}

fn attribute_count(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<usize, Error> {
    let count = rb_self.with(ruby, |cursor| cursor.attribute_count())?;
    Ok(count.unwrap_or(0))
}

fn has_attributes(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<bool, Error> {
    let has_attributes = rb_self.with(ruby, |cursor| cursor.has_attributes())?;
    Ok(has_attributes.unwrap_or(false))
}

fn has_value(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<bool, Error> {
    let has_value = rb_self.with(ruby, |cursor| cursor.has_value())?;
    Ok(has_value.unwrap_or(false))
}

fn is_empty_element(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<bool, Error> {
    let is_empty = rb_self.with(ruby, |cursor| cursor.is_empty_element())?;
    Ok(is_empty.unwrap_or(true))
}

/// Always `false`, as in libxml2.
fn is_default(_rb_self: Obj<Reader>) -> bool {
    false
}

fn depth(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<usize, Error> {
    let depth = rb_self.with(ruby, |cursor| cursor.depth())?;
    Ok(depth.unwrap_or(0))
}

fn node_type(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<i32, Error> {
    let node_type = rb_self.with(ruby, |cursor| cursor.node_type() as i32)?;
    Ok(node_type.unwrap_or(0))
}

fn state(ruby: &Ruby, rb_self: Obj<Reader>) -> Result<i32, Error> {
    let state = rb_self.with(ruby, |cursor| cursor.state() as i32)?;
    Ok(state.unwrap_or(0))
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

fn encoding(rb_self: Obj<Reader>) -> Result<Value, Error> {
    rb_self.ivar_get("@encoding")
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
