//! The input of the XML parsers: its encoding, and text from bytes. The core
//! decodes UTF-8 and UTF-16, and Ruby the rest.

use super::document;
use super::parse::syntax_error_class;
use super::syntax_error::{self, XmlError};
use crate::support::string_bytes;
use lobzique_core::xml::{detect_encoding, named_encoding, Decoder, Detector, Encoding, Input};
use magnus::{block::Proc, prelude::*, Error, Object, RArray, RString, Ruby, Value};
use std::cell::{Cell, RefCell};

/// What reads an encoding.
enum Opened {
    Core(Decoder),
    /// `Document.decoder`
    Ruby(Proc),
    /// Nothing does.
    Unsupported(String),
    /// The input is not in it.
    Failed(Input),
}

/// `None` for an encoding that Ruby can't decode either.
fn open(ruby: &Ruby, encoding: Encoding) -> Result<Option<Opened>, Error> {
    Ok(match encoding {
        Encoding::Utf8 => Some(Opened::Core(Decoder::utf8())),
        Encoding::Utf16Le => Some(Opened::Core(Decoder::utf16(false))),
        Encoding::Utf16Be => Some(Opened::Core(Decoder::utf16(true))),
        Encoding::Contradicted(name) => Some(Opened::Failed(Input::contradicted(&name))),
        Encoding::Other(name) => {
            let decoder: Option<Proc> = ruby
                .get_inner(&document::DOCUMENT)
                .funcall("decoder", (name,))?;
            decoder.map(Opened::Ruby)
        }
    })
}

pub fn is_supported(ruby: &Ruby, name: &str) -> Result<bool, Error> {
    Ok(open(ruby, named_encoding(name, b""))?.is_some())
}

/// Opens the encoding that the caller names or else the one that was detected.
/// Returns whether the caller's was used.
fn open_first(
    ruby: &Ruby,
    label: Option<&[u8]>,
    detected: Encoding,
    bytes: &[u8],
    url: Value,
    errors: RArray,
) -> Result<(Opened, bool), Error> {
    if let Some(label) = label {
        let name = String::from_utf8_lossy(label);
        if let Some(opened) = open(ruby, named_encoding(&name, bytes))? {
            return Ok((opened, true));
        }
        // As in libxml2, which then looks for another encoding.
        errors.push(unsupported(ruby, &name, Some(label), url)?)?;
    }
    let name = match &detected {
        Encoding::Other(name) => name.clone(),
        _ => String::new(),
    };
    let opened = open(ruby, detected)?.unwrap_or(Opened::Unsupported(name));
    Ok((opened, false))
}

/// The warning about an encoding that the caller named.
pub fn unsupported(
    ruby: &Ruby,
    name: &str,
    label: Option<&[u8]>,
    file: Value,
) -> Result<magnus::Exception, Error> {
    let message = format!("Unsupported encoding: {name}");
    let error = XmlError {
        domain: 1,
        code: 32,
        message: &message,
        level: 1,
        file,
        line: 0,
        column: 0,
        str1: label,
        path: None,
    };
    syntax_error::wrap(ruby, syntax_error_class(ruby)?, &error)
}

/// The text of the next bytes, and whether they are all valid.
fn call(ruby: &Ruby, decoder: Proc, bytes: &[u8], is_last: bool) -> Result<(Vec<u8>, bool), Error> {
    let (text, is_valid): (RString, bool) = decoder.call((ruby.str_from_slice(bytes), is_last))?;
    Ok((string_bytes(text), is_valid))
}

/// The text that Ruby decoded, for the core.
fn decoded(lines: &mut Decoder, (text, is_valid): (Vec<u8>, bool), is_last: bool) -> Input {
    if is_valid {
        lines.decode(text, is_last)
    } else {
        lines.undecodable_after(String::from_utf8_lossy(&text).into_owned())
    }
}

pub struct Decoded {
    pub input: Input,
    /// It was in the encoding that the caller names.
    pub is_labelled: bool,
    /// It was not read in the encoding that it declares, which nothing reads.
    pub is_unsupported: bool,
}

/// The whole input.
pub fn decode_input(
    ruby: &Ruby,
    bytes: &[u8],
    label: Option<&[u8]>,
    recover: bool,
    url: Value,
    errors: RArray,
) -> Result<Decoded, Error> {
    let recovering = |decoder: Decoder| match recover {
        true => decoder.recovering(),
        false => decoder,
    };
    let detected = detect_encoding(bytes);
    let (opened, is_labelled) = open_first(ruby, label, detected, bytes, url, errors)?;
    let is_unsupported = matches!(opened, Opened::Unsupported(_));
    let input = match opened {
        Opened::Core(decoder) => recovering(decoder).decode(bytes.to_vec(), true),
        Opened::Ruby(decoder) => {
            let text = call(ruby, decoder, bytes, true)?;
            decoded(&mut recovering(Decoder::utf8()), text, true)
        }
        Opened::Unsupported(name) if recover => Input::recovered_unsupported(&name, bytes.to_vec()),
        Opened::Unsupported(name) => Input::unsupported(&name),
        Opened::Failed(input) => input,
    };
    Ok(Decoded {
        input,
        is_labelled,
        is_unsupported,
    })
}

enum State {
    Detecting(Detector),
    Decoding(Decoder),
}

/// Decodes input that comes in pieces. The Ruby object that has it keeps the
/// decoder of Ruby in a hidden instance variable.
pub struct PieceDecoder {
    label: Option<Vec<u8>>,
    state: RefCell<State>,
    uses_ruby: Cell<bool>,
}

const DECODER: &str = "decoder";

impl Default for PieceDecoder {
    fn default() -> PieceDecoder {
        PieceDecoder::new(None)
    }
}

impl PieceDecoder {
    pub fn new(label: Option<Vec<u8>>) -> PieceDecoder {
        PieceDecoder {
            label,
            state: RefCell::new(State::Detecting(Detector::default())),
            uses_ruby: Cell::new(false),
        }
    }

    /// The text of the next bytes. `None` while there are too few of them to tell
    /// the encoding. After the last ones there is always some.
    pub fn decode(
        &self,
        ruby: &Ruby,
        owner: impl Object,
        bytes: Vec<u8>,
        is_last: bool,
        url: Value,
        errors: RArray,
    ) -> Result<Option<Input>, Error> {
        let detected = match &mut *self.state.borrow_mut() {
            State::Decoding(_) => None,
            State::Detecting(detector) => match detector.detect(&bytes, is_last) {
                Some(detected) => Some(detected),
                None => return Ok(None),
            },
        };
        let bytes = match detected {
            None => bytes,
            Some((encoding, bytes)) => {
                let label = self.label.as_deref();
                let (opened, _) = open_first(ruby, label, encoding, &bytes, url, errors)?;
                let decoder = match opened {
                    Opened::Core(decoder) => decoder,
                    Opened::Ruby(decoder) => {
                        owner.ivar_set(DECODER, decoder)?;
                        self.uses_ruby.set(true);
                        Decoder::utf8()
                    }
                    Opened::Unsupported(name) => return Ok(Some(Input::unsupported(&name))),
                    Opened::Failed(input) => return Ok(Some(input)),
                };
                *self.state.borrow_mut() = State::Decoding(decoder);
                bytes
            }
        };
        let text = if self.uses_ruby.get() {
            call(ruby, owner.ivar_get(DECODER)?, &bytes, is_last)?
        } else {
            (bytes, true)
        };
        Ok(match &mut *self.state.borrow_mut() {
            State::Decoding(decoder) => Some(decoded(decoder, text, is_last)),
            State::Detecting(_) => None,
        })
    }
}

/// What libxml2 reads at a time.
const READ_SIZE: usize = 4000;
/// Interrupts are handled between pieces of a string.
const PIECE_SIZE: usize = 1 << 16;

/// The next bytes of an IO. Empty at its end.
pub fn read_io(io: Value) -> Result<Vec<u8>, Error> {
    let bytes: Option<RString> = io.funcall("read", (READ_SIZE,))?;
    Ok(bytes.map(string_bytes).unwrap_or_default())
}

/// A copy of a string to parse, because the caller can change the string.
pub struct Pieces {
    bytes: Vec<u8>,
    position: Cell<usize>,
}

impl Pieces {
    pub fn new(bytes: Vec<u8>) -> Pieces {
        Pieces {
            bytes,
            position: Cell::new(0),
        }
    }

    pub fn rewind(&self) {
        self.position.set(0);
    }

    /// The next bytes, and whether they are the last.
    pub fn next(&self) -> (Vec<u8>, bool) {
        let start = self.position.get();
        let end = self.bytes.len().min(start + PIECE_SIZE);
        self.position.set(end);
        (self.bytes[start..end].to_vec(), end == self.bytes.len())
    }
}
