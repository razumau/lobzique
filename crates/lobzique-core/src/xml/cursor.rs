use super::error::{Code, Failure};
use crate::xpath::chars::is_xml_char;

/// Reads the grammar's terminals from a text whose characters are all `Char`s.
pub(super) struct Cursor<'a> {
    pub text: &'a str,
    pub position: usize,
}

pub(super) type Read<T> = Result<T, Failure>;

// Without the hints, whether these are inlined changes with unrelated code in the
// tokenizer, at up to 10% of a parse.
impl<'a> Cursor<'a> {
    pub fn new(text: &'a str, position: usize) -> Cursor<'a> {
        Cursor { text, position }
    }

    #[inline]
    pub fn rest(&self) -> &'a str {
        &self.text[self.position..]
    }

    #[inline]
    pub fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.position).copied()
    }

    #[inline]
    pub fn is_at_end(&self) -> bool {
        self.position == self.text.len()
    }

    #[inline]
    pub fn looking_at(&self, string: &str) -> bool {
        self.rest().starts_with(string)
    }

    /// Whether `string` was next. It is then read.
    #[inline]
    pub fn take(&mut self, string: &str) -> bool {
        let found = self.looking_at(string);
        if found {
            self.position += string.len();
        }
        found
    }

    pub fn failure(&self, code: Code, message: impl Into<String>) -> Failure {
        Failure {
            at_end: self.is_at_end(),
            ..Failure::new(code, self.position, message)
        }
    }

    pub fn fail<T>(&self, code: Code, message: impl Into<String>) -> Read<T> {
        Err(self.failure(code, message))
    }

    #[inline]
    pub fn expect(&mut self, string: &str, code: Code) -> Read<()> {
        if self.take(string) {
            return Ok(());
        }
        self.fail(code, format!("Expected '{string}'"))
    }

    /// `S?`
    pub fn skip_space(&mut self) -> bool {
        let rest = self.rest();
        let length = rest
            .bytes()
            .position(|byte| !is_space(byte))
            .unwrap_or(rest.len());
        crate::work::add(length);
        self.position += length;
        length > 0
    }

    /// `S`
    pub fn space(&mut self) -> Read<()> {
        if self.skip_space() {
            return Ok(());
        }
        self.fail(Code::SpaceRequired, "Expected white space")
    }

    /// `Eq`
    pub fn equals(&mut self, code: Code) -> Read<()> {
        self.skip_space();
        self.expect("=", code)?;
        self.skip_space();
        Ok(())
    }

    pub fn name(&mut self) -> Read<&'a str> {
        if !self.rest().starts_with(is_name_start) {
            return self.fail(Code::NameRequired, "Expected a name");
        }
        self.name_token()
    }

    /// `Nmtoken`
    pub fn name_token(&mut self) -> Read<&'a str> {
        let rest = self.rest();
        let length = rest.find(|c| !is_name_char(c)).unwrap_or(rest.len());
        if length == 0 {
            return self.fail(Code::NameRequired, "Expected a name token");
        }
        crate::work::add(length);
        self.position += length;
        Ok(&rest[..length])
    }

    /// The text up to `end`, which is read too.
    pub fn until(&mut self, end: &str, code: Code) -> Read<&'a str> {
        let rest = self.rest();
        let found = rest.find(end);
        crate::work::add(found.unwrap_or(rest.len()));
        match found {
            Some(length) => {
                self.position += length + end.len();
                Ok(&rest[..length])
            }
            None => {
                self.position = self.text.len();
                self.fail(code, format!("Expected '{end}'"))
            }
        }
    }

    /// The text between quotes.
    pub fn quoted(&mut self, code: Code) -> Read<&'a str> {
        for quote in ["\"", "'"] {
            if self.take(quote) {
                return self.until(quote, code);
            }
        }
        self.fail(code, "Expected a quoted value")
    }

    /// `CharRef`, after its `&#`. An invalid one is read up to its last digit, or
    /// its `;` if that is next.
    pub fn character_reference(&mut self) -> Read<char> {
        let radix = if self.take("x") { 16 } else { 10 };
        let start = self.position;
        let result = self.character_number(radix);
        if result.is_err() {
            let rest = &self.text[start..];
            let digits = rest.find(|c: char| !c.is_digit(radix));
            self.position = start + digits.unwrap_or(rest.len());
            self.take(";");
        }
        result
    }

    fn character_number(&mut self, radix: u32) -> Read<char> {
        let start = self.position;
        let rest = self.rest();
        let length = rest
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(rest.len());
        let digits = &rest[..length];
        self.position += length;
        if self.is_at_end() {
            return self.fail(Code::InvalidCharacterReference, "Expected ';'");
        }
        let valid =
            self.take(";") && !digits.is_empty() && digits.chars().all(|c| c.is_digit(radix));
        let character = valid
            .then(|| u32::from_str_radix(digits, radix).ok())
            .flatten()
            .and_then(char::from_u32)
            .filter(|&c| is_xml_char(c));
        character.ok_or_else(|| {
            let message = "Invalid character reference";
            Failure::new(Code::InvalidCharacterReference, start, message)
        })
    }

    /// `Comment`, after its `<!--`.
    pub fn comment(&mut self) -> Read<&'a str> {
        let comment = self.until("--", Code::Comment)?;
        if self.take(">") {
            return Ok(comment);
        }
        self.fail(Code::Comment, "'--' is not allowed in a comment")
    }

    /// `PITarget`
    pub fn target(&mut self) -> Read<&'a str> {
        let start = self.position;
        let target = self.name()?;
        if target.eq_ignore_ascii_case("xml") {
            let message = "An XML declaration is allowed only at the start of the document";
            return Err(Failure::new(Code::ReservedTarget, start, message));
        }
        Ok(target)
    }

    /// The rest of a `PI` after its target: the data.
    pub fn instruction_data(&mut self) -> Read<&'a str> {
        if self.take("?>") {
            return Ok("");
        }
        self.space()?;
        self.until("?>", Code::ProcessingInstruction)
    }
}

pub(super) fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r')
}

/// `NameStartChar`, fifth edition
pub(super) fn is_name_start(c: char) -> bool {
    matches!(c,
        'a'..='z' | 'A'..='Z' | '_' | ':'
        | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
        | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}'
        | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}'
        | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
}

/// `NameChar`
pub(super) fn is_name_char(c: char) -> bool {
    is_name_start(c)
        || matches!(c, '-' | '.' | '0'..='9' | '\u{B7}'
            | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
}

/// `prefix:local`, or `None` for the prefix. `Err` if the name is not a `QName`.
pub(super) fn split_qualified_name(name: &str) -> Result<(Option<&str>, &str), ()> {
    match name.split_once(':') {
        None => Ok((None, name)),
        Some((prefix, local))
            if !prefix.is_empty() && !local.contains(':') && local.starts_with(is_name_start) =>
        {
            Ok((Some(prefix), local))
        }
        Some(_) => Err(()),
    }
}
