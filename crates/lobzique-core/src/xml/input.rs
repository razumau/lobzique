//! Input bytes to the text that the tokenizer reads.

use super::cursor::is_space;
use super::error::Code;
use crate::xpath::chars::is_xml_char;

/// How to decode a document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    /// A name for the caller to decode. The core has no other decoders.
    Other(String),
    /// The declaration names UTF-16 or UTF-32, but it can be read byte by byte.
    Contradicted(String),
}

/// The encoding that the caller names. In UTF-16 the byte order mark decides
/// the byte order.
pub fn named_encoding(name: &str, bytes: &[u8]) -> Encoding {
    match name.to_ascii_uppercase().as_str() {
        "UTF-8" | "UTF8" => Encoding::Utf8,
        "UTF-16LE" => Encoding::Utf16Le,
        "UTF-16BE" => Encoding::Utf16Be,
        "UTF-16" | "UTF16" => match detect_encoding(bytes) {
            Encoding::Utf16Be => Encoding::Utf16Be,
            _ => Encoding::Utf16Le,
        },
        _ => Encoding::Other(name.to_owned()),
    }
}

/// The encoding of a document that nothing outside it names: XML 1.0, appendix
/// F.
pub fn detect_encoding(bytes: &[u8]) -> Encoding {
    match bytes {
        [0xFF, 0xFE, 0, 0, ..] | [b'<', 0, 0, 0, ..] => return Encoding::Other("UTF-32LE".into()),
        [0, 0, 0xFE, 0xFF, ..] | [0, 0, 0, b'<', ..] => return Encoding::Other("UTF-32BE".into()),
        [0xFF, 0xFE, ..] | [b'<', 0, b'?', 0, ..] => return Encoding::Utf16Le,
        [0xFE, 0xFF, ..] | [0, b'<', 0, b'?', ..] => return Encoding::Utf16Be,
        [0xEF, 0xBB, 0xBF, ..] => return Encoding::Utf8,
        _ => {}
    }
    match declared_encoding(bytes) {
        None => Encoding::Utf8,
        Some(name) => match name.to_ascii_uppercase().as_str() {
            "UTF-8" | "UTF8" => Encoding::Utf8,
            upper
                if ["UTF-16", "UTF-32", "UCS-", "ISO-10646-UCS-"]
                    .iter()
                    .any(|wide| upper.starts_with(wide)) =>
            {
                Encoding::Contradicted(name.to_owned())
            }
            _ => Encoding::Other(name.to_owned()),
        },
    }
}

fn declared_encoding(bytes: &[u8]) -> Option<&str> {
    let declaration = bytes.strip_prefix(b"<?xml")?;
    let end = declaration.windows(2).position(|pair| pair == b"?>")?;
    let declaration = std::str::from_utf8(&declaration[..end]).ok()?;
    let value = declaration
        .split_once("encoding")?
        .1
        .trim_start()
        .strip_prefix('=')?
        .trim_start();
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    value[1..].split(quote).next()
}

/// Finds the encoding of input that comes in pieces.
#[derive(Default)]
pub struct Detector {
    held: Vec<u8>,
    /// How much of `held` was searched for the end of the declaration
    searched: usize,
}

impl Detector {
    /// The encoding and the bytes so far, once they tell it.
    pub fn detect(&mut self, bytes: &[u8], is_last: bool) -> Option<(Encoding, Vec<u8>)> {
        const DECLARATION: &[u8] = b"<?xml";
        self.held.extend_from_slice(bytes);
        let has_end = if self.held.starts_with(DECLARATION) {
            let rest = &self.held[self.searched..];
            let found = rest.windows(2).any(|pair| pair == b"?>");
            self.searched = self.held.len() - 1;
            found
        } else {
            // The longest byte order marks have four bytes.
            self.held.len() >= 4 && !DECLARATION.starts_with(&self.held)
        };
        if !has_end && !is_last {
            return None;
        }
        Some((detect_encoding(&self.held), std::mem::take(&mut self.held)))
    }
}

type InputError = (Code, String);

/// Decoded text with line breaks normalized. It ends before the first thing
/// that no document can have. The parse reports that when it gets there.
#[derive(Clone, Debug)]
pub struct Input {
    pub(super) text: String,
    pub(super) error: Option<InputError>,
}

impl Input {
    pub fn utf8(bytes: Vec<u8>) -> Input {
        Decoder::utf8().decode(bytes, true)
    }

    pub fn utf16(bytes: &[u8], big_endian: bool) -> Input {
        Decoder::utf16(big_endian).decode(bytes.to_vec(), true)
    }

    /// What a decoder made of the input before bytes that it could not decode.
    pub fn undecodable_after(text: String) -> Input {
        Decoder::utf8().undecodable_after(text)
    }

    /// Nothing is read of a document in an unsupported encoding.
    pub fn unsupported(encoding: &str) -> Input {
        let message = format!("Unsupported encoding: {encoding}");
        Input {
            text: String::new(),
            error: Some((Code::UnsupportedEncoding, message)),
        }
    }

    pub fn contradicted(encoding: &str) -> Input {
        let message = format!("Input is not in the encoding it declares: {encoding}");
        Input {
            text: String::new(),
            error: Some((Code::InvalidEncoding, message)),
        }
    }
}

fn first_invalid(text: &str) -> Option<(usize, char)> {
    // Of what UTF-8 can encode, `Char` excludes only controls, U+FFFE and U+FFFF,
    // and the last two start with EF. `fold` is vectorized, unlike `any`.
    let may_be_invalid = |byte: u8| (byte < 0x20) & !is_space(byte) | (byte == 0xEF);
    text.as_bytes()
        .chunks(4096)
        .any(|chunk| {
            chunk
                .iter()
                .fold(false, |found, &b| found | may_be_invalid(b))
        })
        .then(|| text.char_indices().find(|&(_, c)| !is_xml_char(c)))
        .flatten()
}

/// Decodes input that comes in pieces, which can end inside a character or
/// a line break.
pub struct Decoder {
    /// `None` for UTF-8
    utf16_unit: Option<fn([u8; 2]) -> u16>,
    /// The start of a character
    held: Vec<u8>,
    ends_with_return: bool,
}

impl Decoder {
    pub fn utf8() -> Decoder {
        Decoder {
            utf16_unit: None,
            held: Vec::new(),
            ends_with_return: false,
        }
    }

    pub fn utf16(big_endian: bool) -> Decoder {
        Decoder {
            utf16_unit: Some(if big_endian {
                u16::from_be_bytes
            } else {
                u16::from_le_bytes
            }),
            ..Decoder::utf8()
        }
    }

    pub fn decode(&mut self, bytes: Vec<u8>, is_last: bool) -> Input {
        let bytes = if self.held.is_empty() {
            bytes
        } else {
            let mut held = std::mem::take(&mut self.held);
            held.extend(bytes);
            held
        };
        let (text, is_valid) = match self.utf16_unit {
            Some(unit) => self.decode_utf16(&bytes, unit),
            None => self.decode_utf8(bytes),
        };
        if !is_valid || (is_last && !self.held.is_empty()) {
            return self.undecodable_after(text);
        }
        self.normalize(text, None)
    }

    /// The text up to the first invalid bytes, and whether there are none.
    fn decode_utf8(&mut self, bytes: Vec<u8>) -> (String, bool) {
        let error = match String::from_utf8(bytes) {
            Ok(text) => return (text, true),
            Err(error) => error,
        };
        let is_unfinished = error.utf8_error().error_len().is_none();
        let valid = error.utf8_error().valid_up_to();
        let mut bytes = error.into_bytes();
        if is_unfinished {
            self.held = bytes[valid..].to_vec();
        }
        bytes.truncate(valid);
        let text = String::from_utf8(bytes).expect("cut where it stops being valid");
        (text, is_unfinished)
    }

    fn decode_utf16(&mut self, bytes: &[u8], unit: fn([u8; 2]) -> u16) -> (String, bool) {
        let mut text = String::with_capacity(bytes.len() / 2);
        let (pairs, odd) = bytes.as_chunks::<2>();
        for character in char::decode_utf16(pairs.iter().copied().map(unit)) {
            let Err(error) = character.map(|character| text.push(character)) else {
                continue;
            };
            let last = pairs.last().expect("something was decoded");
            let is_high = (0xD800..0xDC00).contains(&error.unpaired_surrogate());
            let decoded: usize = text.chars().map(char::len_utf16).sum();
            if !is_high || decoded + 1 != pairs.len() {
                return (text, false);
            }
            self.held = last.to_vec();
        }
        self.held.extend_from_slice(odd);
        (text, true)
    }

    /// As [`Input::undecodable_after`], for the next piece.
    pub fn undecodable_after(&mut self, text: String) -> Input {
        let message = "Invalid bytes in character encoding".to_owned();
        self.normalize(text, Some((Code::InvalidEncoding, message)))
    }

    fn normalize(&mut self, mut text: String, mut error: Option<InputError>) -> Input {
        if let Some((position, character)) = first_invalid(&text) {
            text.truncate(position);
            let message = format!("Character U+{:04X} is not allowed", u32::from(character));
            error = Some((Code::InvalidCharacter, message));
        }
        if text.is_empty() {
            return Input { text, error };
        }
        // The line break is already in the text before.
        if self.ends_with_return && text.starts_with('\n') {
            text.remove(0);
        }
        self.ends_with_return = text.ends_with('\r');
        if text.contains('\r') {
            text = text.replace("\r\n", "\n").replace('\r', "\n");
        }
        Input { text, error }
    }
}
