//! The regular expressions of the `pattern` facet (XSD 1.0, part 2, appendix F).
//! Matching keeps the set of states it can be in, so it takes time linear in the
//! value.

use super::unicode::{BLOCKS, CATEGORIES, RUNS};
use std::iter::Peekable;
use std::str::Chars;

const MAX_DEPTH: usize = 100;
/// Repetitions are copies, so nested ones multiply.
const MAX_STEPS: usize = if cfg!(miri) { 500 } else { 50_000 };
const LAST: u32 = 0x10_FFFF;

/// `NameStartChar`, fifth edition
const NAME_START: [(u32, u32); 16] = [
    (0x3A, 0x3A),
    (0x41, 0x5A),
    (0x5F, 0x5F),
    (0x61, 0x7A),
    (0xC0, 0xD6),
    (0xD8, 0xF6),
    (0xF8, 0x2FF),
    (0x370, 0x37D),
    (0x37F, 0x1FFF),
    (0x200C, 0x200D),
    (0x2070, 0x218F),
    (0x2C00, 0x2FEF),
    (0x3001, 0xD7FF),
    (0xF900, 0xFDCF),
    (0xFDF0, 0xFFFD),
    (0x1_0000, 0xE_FFFF),
];
/// The rest of `NameChar`
const NAME_REST: [(u32, u32); 5] = [
    (0x2D, 0x2E),
    (0x30, 0x39),
    (0xB7, 0xB7),
    (0x300, 0x36F),
    (0x203F, 0x2040),
];

#[derive(Clone, Debug)]
pub(super) struct Pattern {
    pub source: String,
    steps: Vec<Step>,
}

#[derive(Clone, Debug)]
enum Step {
    Class(Class),
    /// To the next step or to this one
    Fork(usize),
    Jump(usize),
    Match,
}

/// Sorted ranges that don't touch
#[derive(Clone, Debug, Default, PartialEq)]
struct Class(Vec<(u32, u32)>);

enum Node {
    Class(Class),
    Sequence(Vec<Node>),
    Choice(Vec<Node>),
    Repeat(Box<Node>, u32, Option<u32>),
}

impl Pattern {
    pub fn new(source: &str) -> Result<Pattern, String> {
        let mut parser = Parser {
            chars: source.chars().peekable(),
            depth: 0,
        };
        let node = parser.choice()?;
        if let Some(rest) = parser.chars.next() {
            return Err(format!("unexpected '{rest}'"));
        }
        let mut compiler = Compiler {
            steps: Vec::new(),
            work: 0,
        };
        compiler.add(&node)?;
        compiler.steps.push(Step::Match);
        Ok(Pattern {
            source: source.to_owned(),
            steps: compiler.steps,
        })
    }

    /// Whether the pattern matches all of `text`.
    pub fn is_match(&self, text: &str) -> bool {
        let mut current = States::new(self.steps.len());
        let mut next = States::new(self.steps.len());
        current.enter(&self.steps, 0);
        for char in text.chars() {
            crate::work::add(current.list.len());
            next.clear();
            for &state in &current.list {
                if let Step::Class(class) = &self.steps[state] {
                    if class.contains(char as u32) {
                        next.enter(&self.steps, state + 1);
                    }
                }
            }
            std::mem::swap(&mut current, &mut next);
            if current.list.is_empty() {
                return false;
            }
        }
        current.is_in[self.steps.len() - 1]
    }
}

struct States {
    list: Vec<usize>,
    is_in: Vec<bool>,
    pending: Vec<usize>,
}

impl States {
    fn new(length: usize) -> States {
        States {
            list: Vec::new(),
            is_in: vec![false; length],
            pending: Vec::new(),
        }
    }

    fn clear(&mut self) {
        for state in self.list.drain(..) {
            self.is_in[state] = false;
        }
    }

    fn enter(&mut self, steps: &[Step], state: usize) {
        self.pending.push(state);
        while let Some(state) = self.pending.pop() {
            if std::mem::replace(&mut self.is_in[state], true) {
                continue;
            }
            self.list.push(state);
            match steps[state] {
                Step::Fork(other) => self.pending.extend([other, state + 1]),
                Step::Jump(target) => self.pending.push(target),
                Step::Class(_) | Step::Match => {}
            }
        }
    }
}

struct Compiler {
    steps: Vec<Step>,
    /// Counts copies too, as those of nothing add no steps.
    work: usize,
}

impl Compiler {
    fn push(&mut self, step: Step) -> usize {
        self.steps.push(step);
        self.steps.len() - 1
    }

    fn add(&mut self, node: &Node) -> Result<(), String> {
        self.work += 1;
        if self.work > MAX_STEPS {
            return Err("it is too large".to_owned());
        }
        match node {
            Node::Class(class) => {
                self.push(Step::Class(class.clone()));
            }
            Node::Sequence(nodes) => {
                for node in nodes {
                    self.add(node)?;
                }
            }
            Node::Choice(nodes) => {
                let mut ends = Vec::new();
                for (index, node) in nodes.iter().enumerate() {
                    if index + 1 == nodes.len() {
                        self.add(node)?;
                        break;
                    }
                    let fork = self.push(Step::Fork(0));
                    self.add(node)?;
                    ends.push(self.push(Step::Jump(0)));
                    self.steps[fork] = Step::Fork(self.steps.len());
                }
                for end in ends {
                    self.steps[end] = Step::Jump(self.steps.len());
                }
            }
            Node::Repeat(node, min, max) => {
                for _ in 0..*min {
                    self.add(node)?;
                }
                match max {
                    None => {
                        let fork = self.push(Step::Fork(0));
                        self.add(node)?;
                        self.push(Step::Jump(fork));
                        self.steps[fork] = Step::Fork(self.steps.len());
                    }
                    Some(max) => {
                        let mut forks = Vec::new();
                        for _ in *min..*max {
                            forks.push(self.push(Step::Fork(0)));
                            self.add(node)?;
                        }
                        for fork in forks {
                            self.steps[fork] = Step::Fork(self.steps.len());
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

struct Parser<'a> {
    chars: Peekable<Chars<'a>>,
    depth: usize,
}

impl Parser<'_> {
    fn take(&mut self, char: char) -> bool {
        self.chars.next_if_eq(&char).is_some()
    }

    /// `regExp`
    fn choice(&mut self) -> Result<Node, String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err("it is nested too deep".to_owned());
        }
        let mut branches = vec![self.branch()?];
        while self.take('|') {
            branches.push(self.branch()?);
        }
        self.depth -= 1;
        Ok(Node::Choice(branches))
    }

    fn branch(&mut self) -> Result<Node, String> {
        let mut pieces = Vec::new();
        while let Some(&char) = self.chars.peek() {
            if matches!(char, '|' | ')') {
                break;
            }
            let atom = self.atom()?;
            pieces.push(self.quantified(atom)?);
        }
        Ok(Node::Sequence(pieces))
    }

    fn atom(&mut self) -> Result<Node, String> {
        let char = self.chars.next().expect("the caller looked");
        let class = match char {
            '(' => {
                let node = self.choice()?;
                if !self.take(')') {
                    return Err("a '(' is not closed".to_owned());
                }
                return Ok(node);
            }
            '[' => self.class()?,
            '\\' => self.escape()?.0,
            '.' => Class::of(&['\n', '\r']).negated(),
            '?' | '*' | '+' | '{' | '}' | ']' => return Err(format!("unexpected '{char}'")),
            _ => Class::of(&[char]),
        };
        Ok(Node::Class(class))
    }

    fn quantified(&mut self, atom: Node) -> Result<Node, String> {
        let (min, max) = match self.chars.peek() {
            Some('?') => (0, Some(1)),
            Some('*') => (0, None),
            Some('+') => (1, None),
            Some('{') => {
                self.chars.next();
                let min = self.number()?;
                let max = match self.take(',') {
                    false => Some(min),
                    true if self.chars.peek() == Some(&'}') => None,
                    true => Some(self.number()?),
                };
                if self.chars.peek() != Some(&'}') || max.is_some_and(|max| max < min) {
                    return Err("malformed quantity".to_owned());
                }
                (min, max)
            }
            _ => return Ok(atom),
        };
        self.chars.next();
        Ok(Node::Repeat(Box::new(atom), min, max))
    }

    fn number(&mut self) -> Result<u32, String> {
        let mut digits = String::new();
        while let Some(digit) = self.chars.next_if(char::is_ascii_digit) {
            digits.push(digit);
        }
        digits.parse().map_err(|_| "malformed quantity".to_owned())
    }

    /// `charClassExpr`, after its `[`
    fn class(&mut self) -> Result<Class, String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err("it is nested too deep".to_owned());
        }
        let is_negated = self.take('^');
        let mut ranges = Vec::new();
        let mut subtracted = None;
        let mut is_first = true;
        loop {
            let char = self.chars.next().ok_or("a '[' is not closed")?;
            let (class, start) = match char {
                ']' if !is_first => break,
                '[' | ']' => return Err(format!("unexpected '{char}'")),
                '-' if !is_first && self.take('[') => {
                    subtracted = Some(self.class()?);
                    if !self.take(']') {
                        return Err("expected ']' after a subtraction".to_owned());
                    }
                    break;
                }
                '\\' => self.escape()?,
                _ => (Class::of(&[char]), Some(char)),
            };
            is_first = false;
            match start {
                Some(start) if char != '-' && self.starts_range() => {
                    self.chars.next();
                    let end = match self.chars.next() {
                        Some('\\') => self.escape()?.1,
                        end => end,
                    };
                    match end {
                        Some(end) if start <= end => ranges.push((start as u32, end as u32)),
                        _ => return Err("malformed range".to_owned()),
                    }
                }
                _ => ranges.extend(class.0),
            }
        }
        self.depth -= 1;
        let mut class = Class::new(ranges);
        if is_negated {
            class = class.negated();
        }
        if let Some(subtracted) = subtracted {
            class = class.without(&subtracted);
        }
        Ok(class)
    }

    /// Whether a `-` is next that is neither the last character of the group nor the
    /// start of a subtraction.
    fn starts_range(&self) -> bool {
        let mut ahead = self.chars.clone();
        ahead.next() == Some('-') && !matches!(ahead.next(), Some('[' | ']'))
    }

    /// What follows a `\`, and the character if it stands for one.
    fn escape(&mut self) -> Result<(Class, Option<char>), String> {
        let char = self.chars.next().ok_or("nothing after a '\\'")?;
        let single = match char {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            '\\' | '|' | '.' | '?' | '*' | '+' | '(' | ')' | '{' | '}' | '-' | '[' | ']' | '^' => {
                char
            }
            _ => {
                let class = match char.to_ascii_lowercase() {
                    's' => Class::of(&[' ', '\t', '\n', '\r']),
                    'i' => Class(NAME_START.to_vec()),
                    'c' => Class::new([&NAME_START[..], &NAME_REST].concat()),
                    'd' => Class::category("Nd").expect("it is one"),
                    'w' => Class::new(
                        ["P", "Z", "C"]
                            .iter()
                            .flat_map(|name| Class::category(name).expect("it is one").0)
                            .collect(),
                    )
                    .negated(),
                    'p' => self.property()?,
                    _ => return Err(format!("unknown escape '\\{char}'")),
                };
                let is_negated = char.is_ascii_uppercase();
                return Ok((if is_negated { class.negated() } else { class }, None));
            }
        };
        Ok((Class::of(&[single]), Some(single)))
    }

    fn property(&mut self) -> Result<Class, String> {
        if !self.take('{') {
            return Err("expected '{' after '\\p'".to_owned());
        }
        let mut name = String::new();
        while let Some(char) = self.chars.next_if(|&char| char != '}') {
            name.push(char);
        }
        self.chars.next().ok_or("a '{' is not closed")?;
        let found = match name.strip_prefix("Is") {
            Some(block) => Class::block(block),
            None => Class::category(&name),
        };
        found.ok_or_else(|| format!("unknown property '{name}'"))
    }
}

impl Class {
    fn new(mut ranges: Vec<(u32, u32)>) -> Class {
        ranges.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
        for (start, end) in ranges {
            match merged.last_mut() {
                Some(last) if start <= last.1.saturating_add(1) => last.1 = last.1.max(end),
                _ => merged.push((start, end)),
            }
        }
        Class(merged)
    }

    fn of(chars: &[char]) -> Class {
        Class::new(
            chars
                .iter()
                .map(|&char| (char as u32, char as u32))
                .collect(),
        )
    }

    /// A category such as `Lu`, or all that start with a letter.
    fn category(name: &str) -> Option<Class> {
        // Surrogates aren't characters, and `\p{Cs}` isn't in the grammar.
        let wanted = CATEGORIES
            .iter()
            .enumerate()
            .filter(|(_, category)| {
                **category == name || name.len() == 1 && category.starts_with(name)
            })
            .fold(0_u32, |wanted, (index, _)| wanted | 1 << index);
        if name == "Cs" || wanted == 0 {
            return None;
        }
        let ends = RUNS.iter().skip(1).map(|run| (run >> 5) - 1).chain([LAST]);
        let runs = RUNS.iter().zip(ends);
        Some(Class::new(
            runs.filter(|&(run, _)| wanted >> (run & 31) & 1 == 1)
                .map(|(run, end)| (run >> 5, end))
                .collect(),
        ))
    }

    fn block(name: &str) -> Option<Class> {
        // Names that Unicode changed after XSD 1.0
        let current = match name {
            "Greek" => "GreekandCoptic",
            "CombiningMarksforSymbols" => "CombiningDiacriticalMarksforSymbols",
            "PrivateUse" => {
                return Some(Class(vec![
                    (0xE000, 0xF8FF),
                    (0xF_0000, 0xF_FFFD),
                    (0x10_0000, 0x10_FFFD),
                ]))
            }
            _ => name,
        };
        BLOCKS
            .iter()
            .find(|(block, ..)| *block == current)
            .map(|&(_, start, end)| Class(vec![(start, end)]))
    }

    fn negated(&self) -> Class {
        let mut ranges = Vec::with_capacity(self.0.len() + 1);
        let mut next = 0;
        for &(start, end) in &self.0 {
            if start > next {
                ranges.push((next, start - 1));
            }
            next = end + 1;
        }
        if next <= LAST {
            ranges.push((next, LAST));
        }
        Class(ranges)
    }

    fn without(&self, other: &Class) -> Class {
        let mut outside = self.negated().0;
        outside.extend(&other.0);
        Class::new(outside).negated()
    }

    fn contains(&self, char: u32) -> bool {
        let after = self.0.partition_point(|&(start, _)| start <= char);
        after > 0 && char <= self.0[after - 1].1
    }
}

#[cfg(test)]
mod tests {
    use super::{Class, Pattern, NAME_REST, NAME_START};
    use crate::xml::cursor::{is_name_char, is_name_start};

    fn is_match(pattern: &str, text: &str) -> bool {
        let compiled = Pattern::new(pattern).unwrap_or_else(|error| panic!("{pattern}: {error}"));
        compiled.is_match(text)
    }

    #[test]
    fn matches_whole_values() {
        for (pattern, matching, others) in [
            ("", &[""][..], &["a"][..]),
            ("a|bc|", &["a", "bc", ""], &["b", "abc"]),
            ("(ab)*c?", &["", "c", "ababc"], &["aba", "cc"]),
            ("a{2,3}", &["aa", "aaa"], &["a", "aaaa"]),
            ("a{2}b{0}", &["aa"], &["a", "aab"]),
            ("(a?){2,}", &["", "aaaaa"], &["b"]),
            ("^a$", &["^a$"], &["a"]),
            ("a.c", &["abc", "a\tc"], &["a\nc", "ac"]),
            ("[a-c]", &["b"], &["d", "-"]),
            ("[^a-c]", &["d", "\n"], &["a"]),
            ("[a-z-[aeiou]]+", &["bcd"], &["bad"]),
            ("[^x-[y-[z]]]", &["a", "z"], &["x", "y"]),
            ("[-a]", &["-", "a"], &["b"]),
            ("[a-]", &["-", "a"], &["b"]),
            ("[\\w-.]+", &["a-b.c"], &["a b"]),
            ("[\\-\\]]", &["-", "]"], &["\\"]),
            ("\\d{3}-[A-Z]{2}", &["123-AB", "٣٣٣-AB"], &["12-AB"]),
            ("\\i\\c*", &["a:b-1", "_"], &["1", ""]),
            ("\\S+\\s\\S+", &["a b"], &["ab"]),
            ("\\w", &["é", "$", "1"], &[".", " "]),
            ("\\p{Lu}\\P{L}", &["A1"], &["a1", "Ab"]),
            ("\\p{IsBasicLatin}+", &["abc"], &["é"]),
            ("\\p{IsGreek}", &["α"], &["a"]),
        ] {
            for text in matching {
                assert!(is_match(pattern, text), "{pattern} on {text}");
            }
            for text in others {
                assert!(!is_match(pattern, text), "{pattern} on {text}");
            }
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "slow")]
    fn names_are_those_of_the_parser() {
        let start = Class(NAME_START.to_vec());
        let char = Class::new([&NAME_START[..], &NAME_REST].concat());
        for c in '\0'..=char::MAX {
            assert_eq!(start.contains(c as u32), is_name_start(c));
            assert_eq!(char.contains(c as u32), is_name_char(c));
        }
    }

    #[test]
    fn malformed_patterns_are_errors() {
        for pattern in [
            "(",
            ")",
            "a)",
            "*",
            "a**",
            "a{2,1}",
            "a{",
            "a{,2}",
            "[",
            "[]",
            "[a",
            "[b-a]",
            "]",
            "\\",
            "\\q",
            "\\p",
            "\\p{Xx}",
            "\\p{IsNope}",
            "[a-\\d]",
            "[a-[b]c]",
            "}",
        ] {
            assert!(Pattern::new(pattern).is_err(), "{pattern}");
        }
    }

    #[test]
    fn hostile_patterns_are_errors() {
        const HOSTILE: usize = if cfg!(miri) { 200 } else { 100_000 };
        for pattern in [
            "(".repeat(HOSTILE),
            "[^-".repeat(HOSTILE),
            "((((a{99}){99}){99}){99}){99}".to_owned(),
            "(((){9999}){9999}){9999}".to_owned(),
            "a{4294967296}".to_owned(),
        ] {
            assert!(Pattern::new(&pattern).is_err());
        }
    }

    #[test]
    fn matching_does_not_backtrack() {
        let text = "a".repeat(if cfg!(miri) { 50 } else { 20_000 });
        assert!(!is_match("(a*)*(a|a)*(a|aa)+b", &text));
    }
}
