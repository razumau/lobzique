//! The part of lobzique without Ruby: the engine that libxml2 and gumbo
//! are for Nokogiri. Code here must not depend on magnus or rb-sys, so Miri,
//! sanitizers and fuzzers can run it without a Ruby VM. See docs/architecture.md.

#![forbid(unsafe_code)]

pub mod css;
pub mod dom;
pub mod html5;
pub mod work;
pub mod xml;
pub mod xpath;
