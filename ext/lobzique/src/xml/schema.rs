//! `XML::Schema`. The validator is in the core.

use super::document::{self, with_arena};
use super::node::{utf8_string, Node, NODE};
use super::parse::{aggregate, parse_bytes, syntax_error_class};
use super::syntax_error::{self, XmlError};
use crate::support::{displayed_class, optional_arg, string_bytes, warn_deprecated};
use crate::XML;
use lobzique_core::dom;
use lobzique_core::xml::{self, SchemaError, Violation};
use magnus::{
    method, prelude::*, typed_data::Obj, value::Lazy, Error, Exception, IntoValue, RArray, RClass,
    RString, Ruby, TypedData, Value,
};

static SCHEMA: Lazy<RClass> = Lazy::new(|ruby| {
    let class = ruby
        .get_inner(&XML)
        .define_class("Schema", ruby.class_object())
        .unwrap();
    class.undef_default_alloc_func();
    class
});

const FROM_SCHEMA_PARSER: i32 = 16; // XML_FROM_SCHEMASP
const FROM_VALIDATOR: i32 = 17; // XML_FROM_SCHEMASV
const PARSER_INTERNAL: i32 = 3069; // XML_SCHEMAP_INTERNAL
const UNLOCATED_SCHEMA: i32 = 3084; // XML_SCHEMAP_WARN_UNLOCATED_SCHEMA
const WARNING: i32 = 1;
const ERROR: i32 = 2;

#[derive(TypedData)]
#[magnus(class = "Lobzique::XML::Schema", free_immediately)]
struct Schema(xml::Schema);

impl magnus::DataTypeFunctions for Schema {}

/// `Schema.from_document(document, parse_options = ParseOptions::DEFAULT_SCHEMA)`
fn from_document(ruby: &Ruby, class: RClass, args: &[Value]) -> Result<Value, Error> {
    let given = optional_arg(ruby, args, 0);
    if !given.is_kind_of(ruby.get_inner(&NODE)) {
        let message = format!(
            "expected parameter to be a {}, received {}",
            ruby.get_inner(&document::DOCUMENT).inspect(),
            displayed_class(given)
        );
        return Err(Error::new(ruby.exception_type_error(), message));
    }
    let mut document = Obj::<Node>::try_convert(given)?;
    if !given.is_kind_of(ruby.get_inner(&document::DOCUMENT)) {
        warn_deprecated(
            "Passing a Node as the first parameter to Schema.from_document is deprecated. \
             Please pass a Document instead. This will become an error in Nokogiri v1.17.0.",
        )?;
        document = document.document(ruby)?;
    }
    check_well_formed(ruby, document)?;
    let mut parse_options = optional_arg(ruby, args, 1);
    if parse_options.is_nil() {
        let options: RClass = ruby.get_inner(&XML).const_get("ParseOptions")?;
        parse_options = options.const_get("DEFAULT_SCHEMA")?;
    }

    let url: Option<RString> = document.ivar_get("@url")?;
    let base = url.map(|url| String::from_utf8_lossy(&string_bytes(url)).into_owned());
    let compiled = with_arena(ruby, document, move |arena| {
        xml::Schema::new(arena, base.as_deref())
    })?;
    let errors = ruby.ary_new();
    let schema = match compiled {
        Ok(schema) => schema,
        Err(error) => {
            errors.push(schema_error(ruby, PARSER_INTERNAL, ERROR, &error)?)?;
            return Err(aggregate(ruby, errors)?);
        }
    };
    for warning in schema.warnings() {
        errors.push(schema_error(ruby, UNLOCATED_SCHEMA, WARNING, warning)?)?;
    }
    let schema = ruby.obj_wrap_as(Schema(schema), class);
    schema.ivar_set("@errors", errors)?;
    schema.ivar_set("@parse_options", parse_options)?;
    Ok(schema.as_value())
}

/// A parse that recovers from an error keeps the tree before it, which can be a
/// schema that allows more.
fn check_well_formed(ruby: &Ruby, document: Obj<Node>) -> Result<(), Error> {
    let Some(errors) = document.ivar_get::<_, Option<RArray>>("@errors")? else {
        return Ok(());
    };
    let fatal = ruby.ary_new();
    for index in 0..errors.len() {
        let error: Value = errors.entry(index as isize)?;
        if error.is_kind_of(syntax_error_class(ruby)?) && error.funcall("fatal?", ())? {
            fatal.push(error)?;
        }
    }
    if fatal.is_empty() {
        Ok(())
    } else {
        Err(aggregate(ruby, fatal)?)
    }
}

fn schema_error(
    ruby: &Ruby,
    code: i32,
    level: i32,
    fault: &SchemaError,
) -> Result<Exception, Error> {
    let file = fault.file.as_ref().map(|file| utf8_string(ruby, file));
    let error = XmlError {
        domain: FROM_SCHEMA_PARSER,
        code,
        message: &fault.message,
        level,
        file: file.into_value_with(ruby),
        line: fault.line.into(),
        column: 0,
        str1: None,
        path: None,
    };
    syntax_error::wrap(ruby, syntax_error_class(ruby)?, &error)
}

impl Schema {
    /// The violations in a tree, each with the path and line of its node.
    /// Without Ruby, as it runs while an arena is borrowed (docs/architecture.md, "Memory
    /// model").
    fn violations(
        schema: &xml::Schema,
        arena: &dom::Document,
    ) -> Vec<(Violation, Option<Vec<u8>>, u32)> {
        schema
            .validate(arena)
            .into_iter()
            .map(|violation| {
                let path = violation.node.and_then(|node| arena.path(node));
                let line = violation.node.map_or(0, |node| arena.line(node));
                (violation, path, line)
            })
            .collect()
    }
}

fn wrap_violations(
    ruby: &Ruby,
    violations: &[(Violation, Option<Vec<u8>>, u32)],
    file: Value,
) -> Result<RArray, Error> {
    let errors = ruby.ary_new_capa(violations.len());
    let class = syntax_error_class(ruby)?;
    for (violation, path, line) in violations {
        let error = XmlError {
            domain: FROM_VALIDATOR,
            code: violation.code,
            message: &violation.message,
            level: ERROR,
            file,
            line: u64::from(*line),
            column: 0,
            str1: None,
            // As in Nokogiri, where the tree of a file is gone by now
            path: path.as_deref().filter(|_| file.is_nil()),
        };
        errors.push(syntax_error::wrap(ruby, class, &error)?)?;
    }
    Ok(errors)
}

/// `validate_document(document)`
fn validate_document(ruby: &Ruby, rb_self: Obj<Schema>, given: Value) -> Result<RArray, Error> {
    let document = document::unwrap(ruby, given)?;
    let schema = &rb_self.0;
    let violations = with_arena(ruby, document, |arena| Schema::violations(schema, arena))?;
    wrap_violations(ruby, &violations, ruby.qnil().as_value())
}

/// `validate_file(path)`. A file that isn't well-formed has only the errors of its
/// parse.
fn validate_file(ruby: &Ruby, rb_self: Obj<Schema>, path: Value) -> Result<RArray, Error> {
    let bytes: RString = ruby.class_file().funcall("binread", (path,))?;
    let errors = ruby.ary_new();
    let (parsed, _) = parse_bytes(ruby, &string_bytes(bytes), None, path, 0, errors)?;
    if !parsed.is_well_formed() {
        return Ok(errors);
    }
    let violations = Schema::violations(&rb_self.0, &parsed.document);
    wrap_violations(ruby, &violations, path)
}

pub fn init(ruby: &Ruby) -> Result<(), Error> {
    let class = ruby.get_inner(&SCHEMA);
    class.define_singleton_method("from_document", method!(from_document, -1))?;
    class.define_private_method("validate_document", method!(validate_document, 1))?;
    class.define_private_method("validate_file", method!(validate_file, 1))?;
    Ok(())
}
