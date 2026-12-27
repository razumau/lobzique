use std::fmt;

/// How bad an error is, numbered as libxml2's `xmlErrorLevel`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Warning = 1,
    /// A violation of Namespaces in XML. The document is still well-formed.
    Error = 2,
    Fatal = 3,
}

/// What is wrong, numbered as the nearest of libxml2's `xmlParserErrors`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    DocumentEmpty = 4,
    DocumentEnd = 5,
    InvalidCharacterReference = 8,
    InvalidCharacter = 9,
    UndeclaredEntity = 26,
    UnloadedEntity = 27,
    UnparsedEntity = 28,
    ExternalEntityInAttribute = 29,
    UnsupportedEncoding = 32,
    EntityValue = 36,
    LessThanInAttribute = 38,
    AttributeWithoutValue = 41,
    DuplicateAttribute = 42,
    Literal = 44,
    Comment = 45,
    ProcessingInstruction = 47,
    Notation = 49,
    AttributeList = 51,
    ContentModel = 55,
    XmlDeclaration = 57,
    Doctype = 61,
    CDataEndInText = 62,
    CData = 63,
    ReservedTarget = 64,
    SpaceRequired = 65,
    NameRequired = 68,
    GreaterThanRequired = 73,
    TagMismatch = 76,
    TagNotFinished = 77,
    InvalidEncoding = 81,
    InternalSubset = 85,
    EntityLoop = 89,
    EntityBoundary = 90,
    UnknownVersion = 108,
    ResourceLimit = 114,
    ReservedNamespace = 200,
    UndefinedNamespace = 201,
    QualifiedName = 202,
    DuplicateExpandedName = 203,
    Colon = 205,
}

impl Code {
    /// The `xmlErrorDomain` of the code: the parser, or its namespace part.
    pub fn domain(self) -> i32 {
        if self as i32 >= Code::ReservedNamespace as i32 {
            3
        } else {
            1
        }
    }
}

/// Lines and columns count from 1. Columns count characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub code: Code,
    pub level: Level,
    pub message: String,
    pub line: u64,
    pub column: u64,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.line, self.column, self.message)
    }
}

impl std::error::Error for ParseError {}

/// An error before its line and column are known.
#[derive(Debug)]
pub(super) struct Failure {
    pub code: Code,
    pub message: String,
    /// An offset into the text that the failing [`super::cursor::Cursor`] reads.
    pub position: usize,
    /// The text ended too early.
    pub at_end: bool,
}

impl Failure {
    pub fn new(code: Code, position: usize, message: impl Into<String>) -> Failure {
        Failure {
            code,
            message: message.into(),
            position,
            at_end: false,
        }
    }
}
