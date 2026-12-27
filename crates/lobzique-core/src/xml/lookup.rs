//! Finds where the markup at the front of unfinished input ends, so that the
//! tokenizer reads only whole markup and reads it once. The search goes on where
//! it stopped, so its cost does not depend on the size of the pieces.
//!
//! It must agree with the grammar only on well-formed markup. Up to an error
//! both see the same quotes and comments, so whatever follows it can't
//! change what the tokenizer reports.

#[derive(Clone, Copy)]
enum Search {
    /// This text ends it.
    Until(&'static [u8]),
    Tag {
        quote: Option<u8>,
    },
    Reference,
    Doctype {
        in_subset: bool,
        inside: Option<&'static [u8]>,
    },
}

pub(super) struct Lookup {
    search: Search,
    /// Counted from the start of the markup.
    searched: usize,
}

const OPENINGS: [(&[u8], Search); 5] = [
    (b"<!--", Search::Until(b"-->")),
    (b"<![CDATA[", Search::Until(b"]]>")),
    (b"<?", Search::Until(b"?>")),
    (b"</", Search::Until(b">")),
    (
        b"<!DOCTYPE",
        Search::Doctype {
            in_subset: false,
            inside: None,
        },
    ),
];

impl Lookup {
    /// `None` while `markup`, which starts with `<` or `&`, is too short to tell
    /// what it is.
    pub fn new(markup: &[u8]) -> Option<Lookup> {
        if markup.starts_with(b"&") {
            return Some(Lookup {
                search: Search::Reference,
                searched: 1,
            });
        }
        let tag = Lookup {
            search: Search::Tag { quote: None },
            searched: 1,
        };
        if !matches!(markup, [_] | [_, b'!' | b'?' | b'/', ..]) {
            return Some(tag);
        }
        for (opening, search) in OPENINGS {
            if markup.starts_with(opening) {
                return Some(Lookup {
                    search,
                    searched: opening.len(),
                });
            }
            if opening.starts_with(markup) {
                return None;
            }
        }
        Some(tag)
    }

    /// Whether the end is in `markup`, which is what it was the last time and
    /// what came since.
    pub fn finds_end(&mut self, markup: &[u8]) -> bool {
        crate::work::add(markup.len() - self.searched);
        match &mut self.search {
            Search::Until(end) => skip_past(markup, &mut self.searched, end),
            Search::Tag { quote } => {
                for &byte in &markup[self.searched..] {
                    match (*quote, byte) {
                        (Some(open), _) if byte == open => *quote = None,
                        (Some(_), _) => {}
                        (None, b'"' | b'\'') => *quote = Some(byte),
                        // The tag is malformed if it is '<'.
                        (None, b'>' | b'<') => return true,
                        (None, _) => {}
                    }
                }
                self.searched = markup.len();
                false
            }
            Search::Reference => {
                let is_in_reference = |byte: &u8| {
                    byte.is_ascii_alphanumeric() || !byte.is_ascii() || b"#_:-.".contains(byte)
                };
                let rest = &markup[self.searched..];
                self.searched = markup.len();
                !rest.iter().all(is_in_reference)
            }
            Search::Doctype { in_subset, inside } => {
                while self.searched < markup.len() {
                    if let Some(end) = *inside {
                        if !skip_past(markup, &mut self.searched, end) {
                            return false;
                        }
                        *inside = None;
                        continue;
                    }
                    let rest = &markup[self.searched..];
                    let length = match rest[0] {
                        b'"' => {
                            *inside = Some(b"\"");
                            1
                        }
                        b'\'' => {
                            *inside = Some(b"'");
                            1
                        }
                        b'<' if *in_subset => {
                            if rest.starts_with(b"<!--") {
                                *inside = Some(b"-->");
                                4
                            } else if rest.starts_with(b"<?") {
                                *inside = Some(b"?>");
                                2
                            } else if b"<!--".starts_with(rest) {
                                return false;
                            } else {
                                1
                            }
                        }
                        b'[' => {
                            *in_subset = true;
                            1
                        }
                        b']' => {
                            *in_subset = false;
                            1
                        }
                        b'>' if !*in_subset => return true,
                        _ => 1,
                    };
                    self.searched += length;
                }
                false
            }
        }
    }
}

/// Moves `searched` past `end`. If it isn't there, to where the rest of it
/// could still come.
fn skip_past(markup: &[u8], searched: &mut usize, end: &[u8]) -> bool {
    let rest = &markup[*searched..];
    if let Some(position) = rest.windows(end.len()).position(|window| window == end) {
        *searched += position + end.len();
        return true;
    }
    *searched += (rest.len() + 1).saturating_sub(end.len());
    false
}
