//! Input bytes to the text that the tokenizer reads.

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

/// Decoded text with line breaks normalized. It ends before the first thing
/// that no document can have. The parse reports that when it gets there.
#[derive(Clone, Debug)]
pub struct Input {
    pub(super) text: String,
    pub(super) error: Option<(Code, String)>,
}

impl Input {
    pub fn utf8(bytes: Vec<u8>) -> Input {
        match String::from_utf8(bytes) {
            Ok(text) => Input::new(text, None),
            Err(error) => {
                let valid = error.utf8_error().valid_up_to();
                let mut bytes = error.into_bytes();
                bytes.truncate(valid);
                let text = String::from_utf8(bytes).expect("cut where it stops being valid");
                Input::undecodable_after(text)
            }
        }
    }

    pub fn utf16(bytes: &[u8], big_endian: bool) -> Input {
        let unit = if big_endian {
            u16::from_be_bytes
        } else {
            u16::from_le_bytes
        };
        let mut text = String::with_capacity(bytes.len() / 2);
        let units = bytes.as_chunks::<2>().0.iter().copied().map(unit);
        for character in char::decode_utf16(units) {
            match character {
                Ok(character) => text.push(character),
                Err(_) => return Input::undecodable_after(text),
            }
        }
        match bytes.len() % 2 {
            0 => Input::new(text, None),
            _ => Input::undecodable_after(text),
        }
    }

    /// What a decoder made of the input before bytes that it could not decode.
    pub fn undecodable_after(text: String) -> Input {
        let message = "Input is not proper text in its encoding".to_owned();
        Input::new(text, Some((Code::InvalidEncoding, message)))
    }

    /// Nothing is read of a document in an unsupported encoding.
    pub fn unsupported(encoding: &str) -> Input {
        let message = format!("Unsupported encoding: {encoding}");
        Input::new(String::new(), Some((Code::UnsupportedEncoding, message)))
    }

    pub fn contradicted(encoding: &str) -> Input {
        let message = format!("Input is not in the encoding it declares: {encoding}");
        Input::new(String::new(), Some((Code::InvalidEncoding, message)))
    }

    fn new(mut text: String, mut error: Option<(Code, String)>) -> Input {
        if let Some((position, character)) = text.char_indices().find(|&(_, c)| !is_xml_char(c)) {
            text.truncate(position);
            let message = format!("Character U+{:04X} is not allowed", u32::from(character));
            error = Some((Code::InvalidCharacter, message));
        }
        if text.contains('\r') {
            text = text.replace("\r\n", "\n").replace('\r', "\n");
        }
        Input { text, error }
    }

    pub(super) fn without_byte_order_mark(mut self) -> Input {
        if self.text.starts_with('\u{FEFF}') {
            self.text.remove(0);
        }
        self
    }
}
