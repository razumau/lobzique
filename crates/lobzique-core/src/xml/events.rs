//! What the consumers of the [`Tokenizer`] read: its events without the white
//! space that `NOBLANKS` drops, and its errors in one list.

use super::cursor::is_space;
use super::error::{Level, ParseError};
use super::input::Input;
use super::parse::ParseOptions;
use super::tokenizer::{Event, Tokenizer};

pub(super) struct Events {
    tokenizer: Tokenizer,
    no_blanks: bool,
    /// The document or fragment, then the open elements.
    open: Vec<Open>,
    /// White space that is dropped, unless what follows makes it text.
    held_space: Option<(String, u32)>,
    /// What followed white space that was text.
    next: Option<(Event, u32)>,
    tracks_lines: bool,
    /// The line where the last event ended, if lines are tracked
    pub line: u32,
    has_ended: bool,
    pub errors: Vec<ParseError>,
}

#[derive(Default)]
struct Open {
    /// `xml:space="preserve"` is in effect.
    preserves_space: bool,
    has_children: bool,
    ends_with_cdata: bool,
}

impl Events {
    pub fn new(tokenizer: Tokenizer, options: ParseOptions) -> Events {
        Events {
            tokenizer,
            no_blanks: options.no_blanks,
            open: vec![Open::default()],
            held_space: None,
            next: None,
            tracks_lines: false,
            line: 0,
            has_ended: false,
            errors: Vec::new(),
        }
    }

    /// Only for input that is whole.
    pub fn tracking_lines(self) -> Events {
        Events {
            tracks_lines: true,
            ..self
        }
    }

    /// `None` at the end, after a fatal error, which is then the last of
    /// `errors`, and if more input is needed.
    pub fn next_event(&mut self) -> Option<Event> {
        loop {
            let event = match self.next.take() {
                Some((event, line)) => {
                    self.line = line;
                    event
                }
                None => self.pull()?,
            };
            let open = self.open.last_mut().expect("the document stays open");
            if let Some((text, line)) = self.held_space.take() {
                // The whole content of an element, or next to a CDATA section or
                // an entity
                let is_only_child = event == Event::EndElement && !open.has_children;
                if is_only_child || matches!(event, Event::CData(_) | Event::Reference { .. }) {
                    open.has_children = true;
                    self.next = Some((event, std::mem::replace(&mut self.line, line)));
                    return Some(Event::Text {
                        text,
                        has_references: false,
                    });
                }
            }
            let inherited = open.preserves_space;
            match &event {
                Event::EndElement => {
                    self.open.pop();
                }
                Event::Text {
                    text,
                    has_references,
                } if self.no_blanks
                    && !has_references
                    && !inherited
                    && !open.ends_with_cdata
                    && text.bytes().all(is_space) =>
                {
                    self.held_space = Some((text.clone(), self.line));
                    continue;
                }
                Event::Declaration { .. } => {}
                _ => {
                    open.has_children = true;
                    open.ends_with_cdata = matches!(event, Event::CData(_));
                }
            }
            if let Event::StartElement { attributes, .. } = &event {
                let space = attributes.iter().find(|(name, _)| {
                    &*name.local == "space" && name.prefix.as_deref() == Some("xml")
                });
                let preserves_space = space.map_or(inherited, |(_, value)| value == "preserve");
                self.open.push(Open {
                    preserves_space,
                    ..Open::default()
                });
            }
            return Some(event);
        }
    }

    fn pull(&mut self) -> Option<Event> {
        if self.has_ended {
            return None;
        }
        let event = self.tokenizer.next_event();
        self.errors
            .extend(std::iter::from_fn(|| self.tokenizer.take_error()));
        let event = event.unwrap_or_else(|error| {
            self.errors.push(error);
            None
        });
        if self.tracks_lines {
            self.line = self.tokenizer.line();
        }
        self.has_ended = event.is_none() && !self.tokenizer.needs_input();
        event
    }

    pub fn feed(&mut self, input: Input) {
        self.tokenizer.feed(input);
    }

    /// There is no more input.
    pub fn finish(&mut self) {
        self.tokenizer.finish();
    }

    pub fn needs_input(&self) -> bool {
        self.tokenizer.needs_input()
    }

    pub fn has_failed(&self) -> bool {
        self.has_ended
            && self
                .errors
                .last()
                .is_some_and(|error| error.level == Level::Fatal)
    }

    /// The bytes read so far, expansions included.
    pub fn progress(&self) -> usize {
        self.tokenizer.progress()
    }
}
