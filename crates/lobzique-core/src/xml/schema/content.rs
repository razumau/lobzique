//! Content models: which children an element can have. A particle becomes an automaton
//! with counters, so `maxOccurs` costs nothing, and matching takes one step for
//! each child.

use super::components::{Components, ElementId, Name, Process, Symbol, Wildcard};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

#[derive(Clone, Debug)]
pub(super) struct Particle {
    pub min: u32,
    pub max: Option<u32>,
    pub term: Term,
}

#[derive(Clone, Debug)]
pub(super) enum Term {
    Leaf(Leaf),
    Sequence(Rc<[Particle]>),
    Choice(Rc<[Particle]>),
    All(Rc<[Particle]>),
}

#[derive(Clone, Debug)]
pub(super) enum Leaf {
    Element(ElementId),
    Wildcard(Wildcard),
}

impl Particle {
    pub fn once(term: Term) -> Particle {
        Particle {
            min: 1,
            max: Some(1),
            term,
        }
    }

    /// 3.9.6, "Particle Emptiable"
    pub fn is_emptiable(&self) -> bool {
        self.min == 0
            || match &self.term {
                Term::Leaf(_) => false,
                Term::Sequence(items) | Term::All(items) => items.iter().all(Self::is_emptiable),
                Term::Choice(items) => items.iter().any(Self::is_emptiable),
            }
    }
}

#[derive(Debug)]
pub(super) struct Model {
    steps: Vec<Step>,
    leaves: Vec<Leaf>,
    /// The leaves that can be next at each step, for a model without counters
    next: Option<HashMap<usize, Next>>,
}

#[derive(Debug, Default)]
struct Next {
    leaves: Vec<(usize, usize)>,
    can_end: bool,
}

#[derive(Debug)]
enum Step {
    /// Takes the child that matches a leaf, and goes to the step.
    Leaf(usize, usize),
    Fork(Vec<usize>),
    /// Starts the counter of a loop with this body and minimum.
    Begin(usize, u32),
    /// After the body of a loop
    Repeat(Loop),
    /// The leaves of an `all`, each with whether it is required
    All(Vec<(usize, bool)>),
    End,
}

#[derive(Clone, Copy, Debug)]
struct Loop {
    min: u32,
    max: Option<u32>,
    body: usize,
    next: usize,
    /// The body can be empty, so any number of repetitions can be.
    is_emptiable: bool,
}

/// Where a parent is in its model
#[derive(Clone, Debug)]
pub(super) enum Position {
    /// The model has no counters. Being deterministic, it is at one step.
    Step(usize),
    Counting(Vec<State>),
    All(Vec<bool>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct State {
    step: usize,
    counters: Vec<Counter>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Counter {
    count: u32,
    /// That of the loop
    min: u32,
    /// Whether this repetition took a child
    has_moved: bool,
}

impl State {
    /// Whether this state allows all that the other one does: past the minimum,
    /// fewer repetitions leave more. Without this there could be a state for
    /// each child.
    fn dominates(&self, other: &State) -> bool {
        let pairs = || self.counters.iter().zip(&other.counters);
        self.step == other.step
            && self != other
            && pairs().all(|(own, other)| {
                own.has_moved == other.has_moved
                    && (own.count == other.count || (own.min..other.count).contains(&own.count))
            })
    }
}

/// Models with nested counters of varying range can be in many states.
const MAX_STATES: usize = 10_000;

/// A child that a model allows
#[derive(Clone, Copy)]
pub(super) enum Match<'a> {
    Element(ElementId),
    Wildcard(&'a Wildcard),
}

impl Model {
    pub fn new(particle: Option<&Particle>) -> Model {
        let mut model = Model {
            steps: vec![Step::End],
            leaves: Vec::new(),
            next: None,
        };
        // The first step is where matching starts.
        model.steps.push(Step::End);
        let start = match particle {
            Some(particle) => model.add(particle, 0),
            None => 0,
        };
        model.steps[1] = Step::Fork(vec![start]);
        let has_counters = |step: &Step| matches!(step, Step::Begin(..) | Step::All(_));
        if !model.steps.iter().any(has_counters) {
            let mut next = HashMap::from([(1, model.closure(1))]);
            for step in &model.steps {
                if let Step::Leaf(_, target) = step {
                    next.entry(*target)
                        .or_insert_with(|| model.closure(*target));
                }
            }
            model.next = Some(next);
        }
        model
    }

    fn push(&mut self, step: Step) -> usize {
        self.steps.push(step);
        self.steps.len() - 1
    }

    fn leaf(&mut self, leaf: &Leaf) -> usize {
        self.leaves.push(leaf.clone());
        self.leaves.len() - 1
    }

    /// Adds the steps of a particle before the step `next`, and returns the first one.
    fn add(&mut self, particle: &Particle, next: usize) -> usize {
        match (particle.min, particle.max) {
            (1, Some(1)) => self.add_term(&particle.term, next),
            (0, Some(1)) => {
                let term = self.add_term(&particle.term, next);
                self.push(Step::Fork(vec![term, next]))
            }
            (0 | 1, None) => {
                let again = self.push(Step::End);
                let term = self.add_term(&particle.term, again);
                self.steps[again] = Step::Fork(vec![term, next]);
                if particle.min == 0 {
                    again
                } else {
                    term
                }
            }
            (min, max) => {
                let repeat = self.push(Step::End);
                let body = self.add_term(&particle.term, repeat);
                let is_emptiable = Particle::once(particle.term.clone()).is_emptiable();
                self.steps[repeat] = Step::Repeat(Loop {
                    min,
                    max,
                    body,
                    next,
                    is_emptiable,
                });
                let begin = self.push(Step::Begin(body, min));
                if min == 0 || is_emptiable {
                    self.push(Step::Fork(vec![begin, next]))
                } else {
                    begin
                }
            }
        }
    }

    fn add_term(&mut self, term: &Term, next: usize) -> usize {
        match term {
            Term::Leaf(leaf) => {
                let leaf = self.leaf(leaf);
                self.push(Step::Leaf(leaf, next))
            }
            Term::Sequence(items) => items
                .iter()
                .rev()
                .fold(next, |next, item| self.add(item, next)),
            Term::Choice(items) => {
                let starts = items.iter().map(|item| self.add(item, next)).collect();
                self.push(Step::Fork(starts))
            }
            Term::All(items) => {
                let members = items
                    .iter()
                    .map(|item| match &item.term {
                        Term::Leaf(leaf) => (self.leaf(leaf), item.min > 0),
                        _ => unreachable!("the compiler checked that it has only elements"),
                    })
                    .collect();
                self.push(Step::All(members))
            }
        }
    }

    /// Follows the steps that take no child, without counters.
    fn closure(&self, start: usize) -> Next {
        let mut found = Next::default();
        let mut seen = HashSet::new();
        let mut pending = vec![start];
        while let Some(step) = pending.pop() {
            if !seen.insert(step) {
                continue;
            }
            match &self.steps[step] {
                Step::Leaf(leaf, target) => found.leaves.push((*leaf, *target)),
                Step::Fork(targets) => pending.extend(targets.iter().rev()),
                Step::End => found.can_end = true,
                Step::Begin(..) | Step::Repeat(_) | Step::All(_) => {
                    unreachable!("the model has no counters")
                }
            }
        }
        found
    }

    pub fn start(&self) -> Position {
        if let Some((required, _)) = self.all() {
            return Position::All(vec![false; required.len()]);
        }
        match self.next {
            Some(_) => Position::Step(1),
            None => Position::Counting(self.expand(vec![State {
                step: 1,
                counters: Vec::new(),
            }])),
        }
    }

    /// The members of an `all`, which is always the whole model, and whether the model can
    /// be empty.
    fn all(&self) -> Option<(&[(usize, bool)], bool)> {
        let Step::Fork(targets) = &self.steps[1] else {
            return None;
        };
        match &self.steps[targets[0]] {
            Step::All(members) => Some((members, false)),
            Step::Fork(targets) => match targets.first().map(|&target| &self.steps[target]) {
                Some(Step::All(members)) => Some((members, true)),
                _ => None,
            },
            _ => None,
        }
    }

    /// All states that can be reached without a child: at leaves, or at the end.
    fn expand(&self, mut pending: Vec<State>) -> Vec<State> {
        let mut seen: HashSet<State> = HashSet::new();
        let mut states = Vec::new();
        while let Some(mut state) = pending.pop() {
            if seen.len() >= MAX_STATES || !seen.insert(state.clone()) {
                continue;
            }
            crate::work::add(1);
            match &self.steps[state.step] {
                Step::Leaf(..) | Step::End => states.push(state),
                Step::Fork(targets) => pending.extend(targets.iter().rev().map(|&step| State {
                    step,
                    counters: state.counters.clone(),
                })),
                Step::Begin(body, min) => {
                    state.step = *body;
                    state.counters.push(Counter {
                        count: 0,
                        min: *min,
                        has_moved: false,
                    });
                    pending.push(state);
                }
                Step::Repeat(repeat) => {
                    let counter = state.counters.pop().expect("Begin added it");
                    let count = match repeat.max {
                        Some(_) => counter.count + 1,
                        // Past the minimum all counts are the same.
                        None => (counter.count + 1).min(repeat.min),
                    };
                    if count >= repeat.min || repeat.is_emptiable {
                        pending.push(State {
                            step: repeat.next,
                            counters: state.counters.clone(),
                        });
                    }
                    if counter.has_moved && repeat.max.is_none_or(|max| count < max) {
                        state.step = repeat.body;
                        state.counters.push(Counter {
                            count,
                            min: repeat.min,
                            has_moved: false,
                        });
                        pending.push(state);
                    }
                }
                Step::All(_) => unreachable!("an all is the whole model"),
            }
        }
        let is_needed = |state: &State| !states.iter().any(|other| other.dominates(state));
        let needed = states.iter().filter(|state| is_needed(state));
        needed.cloned().collect()
    }

    /// Moves past a child. None if it isn't allowed, and then `position` stays.
    pub fn advance(
        &self,
        components: &Components,
        position: &mut Position,
        name: Name,
    ) -> Option<Match<'_>> {
        match position {
            Position::Step(step) => {
                let next = &self.next.as_ref().expect("it has no counters")[step];
                let (found, target) = next.leaves.iter().find_map(|&(leaf, target)| {
                    Some((self.leaves[leaf].matches(components, name)?, target))
                })?;
                *step = target;
                Some(found)
            }
            Position::Counting(states) => {
                let mut found = None;
                let mut moved = Vec::new();
                for state in states.iter() {
                    let Step::Leaf(leaf, target) = self.steps[state.step] else {
                        continue;
                    };
                    let Some(matched) = self.leaves[leaf].matches(components, name) else {
                        continue;
                    };
                    found.get_or_insert(matched);
                    let mut counters = state.counters.clone();
                    for counter in &mut counters {
                        counter.has_moved = true;
                    }
                    moved.push(State {
                        step: target,
                        counters,
                    });
                }
                if found.is_some() {
                    *states = self.expand(moved);
                }
                found
            }
            Position::All(seen) => {
                let (members, _) = self.all().expect("it is one");
                let (index, found) =
                    members.iter().enumerate().find_map(|(index, (leaf, _))| {
                        Some((index, self.leaves[*leaf].matches(components, name)?))
                    })?;
                if std::mem::replace(&mut seen[index], true) {
                    return None;
                }
                Some(found)
            }
        }
    }

    pub fn can_end(&self, position: &Position) -> bool {
        match position {
            Position::Step(step) => self.next.as_ref().expect("it has no counters")[step].can_end,
            Position::Counting(states) => states
                .iter()
                .any(|state| matches!(self.steps[state.step], Step::End)),
            Position::All(seen) => {
                let (members, can_be_empty) = self.all().expect("it is one");
                can_be_empty && !seen.contains(&true)
                    || members
                        .iter()
                        .zip(seen)
                        .all(|((_, is_required), is_seen)| *is_seen || !is_required)
            }
        }
    }

    /// The children that would be allowed next
    pub fn expected(&self, components: &Components, position: &Position) -> Vec<String> {
        let leaves: Vec<usize> = match position {
            Position::Step(step) => self.next.as_ref().expect("it has no counters")[step]
                .leaves
                .iter()
                .map(|(leaf, _)| *leaf)
                .collect(),
            Position::Counting(states) => states
                .iter()
                .filter_map(|state| match self.steps[state.step] {
                    Step::Leaf(leaf, _) => Some(leaf),
                    _ => None,
                })
                .collect(),
            Position::All(seen) => {
                let (members, _) = self.all().expect("it is one");
                let missing = members.iter().zip(seen).filter(|(_, is_seen)| !**is_seen);
                missing.map(|((leaf, _), _)| *leaf).collect()
            }
        };
        let mut names = Vec::new();
        for leaf in leaves {
            let name = match &self.leaves[leaf] {
                Leaf::Element(id) => components.symbols.describe(components.elements[id.0].name),
                Leaf::Wildcard(_) => "*".to_owned(),
            };
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }

    /// Two particles that could take the same child, which "Unique Particle Attribution"
    /// (3.8.6) forbids. Counters are taken into account only as far as
    /// a loop with a fixed count either goes on or ends.
    pub fn ambiguity(&self, components: &Components) -> Option<String> {
        let targets = self.steps.iter().filter_map(|step| match step {
            Step::Leaf(_, target) => Some(*target),
            _ => None,
        });
        let mut starts: Vec<usize> = targets.chain([1]).collect();
        starts.sort_unstable();
        starts.dedup();
        starts
            .into_iter()
            .flat_map(|start| self.next_together(start))
            .find_map(|leaves| self.conflict(components, &leaves))
    }

    /// Sets of leaves that can be next at the same time
    fn next_together(&self, start: usize) -> Vec<Vec<usize>> {
        const MAX_SETS: usize = 64;
        struct Set {
            pending: Vec<usize>,
            seen: HashSet<usize>,
            leaves: Vec<usize>,
        }
        let mut sets = vec![Set {
            pending: vec![start],
            seen: HashSet::new(),
            leaves: Vec::new(),
        }];
        let mut done = Vec::new();
        while let Some(mut set) = sets.pop() {
            while let Some(step) = set.pending.pop() {
                if !set.seen.insert(step) {
                    continue;
                }
                match &self.steps[step] {
                    Step::Leaf(leaf, _) => set.leaves.push(*leaf),
                    Step::Fork(targets) => set.pending.extend(targets),
                    Step::Begin(body, _) => set.pending.push(*body),
                    Step::Repeat(repeat) => {
                        let is_exclusive = repeat.max == Some(repeat.min) && !repeat.is_emptiable;
                        if !is_exclusive {
                            set.pending.push(repeat.next);
                        } else if sets.len() + done.len() < MAX_SETS {
                            let mut pending = set.pending.clone();
                            pending.push(repeat.next);
                            sets.push(Set {
                                pending,
                                seen: set.seen.clone(),
                                leaves: set.leaves.clone(),
                            });
                        }
                        set.pending.push(repeat.body);
                    }
                    Step::All(members) => set.leaves.extend(members.iter().map(|(leaf, _)| leaf)),
                    Step::End => {}
                }
            }
            done.push(set.leaves);
        }
        done
    }

    fn conflict(&self, components: &Components, leaves: &[usize]) -> Option<String> {
        let mut names = HashSet::new();
        let mut wildcards: Vec<&Wildcard> = Vec::new();
        for &leaf in leaves {
            match &self.leaves[leaf] {
                Leaf::Element(id) => {
                    let element = &components.elements[id.0];
                    for id in [*id].iter().chain(&element.members) {
                        let name = components.elements[id.0].name;
                        if !names.insert(name) {
                            return Some(components.symbols.describe(name));
                        }
                    }
                }
                Leaf::Wildcard(wildcard) => {
                    let overlaps =
                        |other: &&Wildcard| other.namespaces.overlaps(&wildcard.namespaces);
                    if wildcards.iter().any(overlaps) {
                        return Some("*".to_owned());
                    }
                    wildcards.push(wildcard);
                }
            }
        }
        names
            .into_iter()
            .filter(|name| {
                let namespace = name.namespace;
                wildcards.iter().any(|w| w.namespaces.allow(namespace))
            })
            .map(|name| components.symbols.describe(name))
            .min()
    }

    /// The elements of the model, for "Element Declarations Consistent"
    pub fn elements(&self) -> impl Iterator<Item = ElementId> + '_ {
        self.leaves.iter().filter_map(|leaf| match leaf {
            Leaf::Element(id) => Some(*id),
            Leaf::Wildcard(_) => None,
        })
    }
}

impl Leaf {
    fn matches(&self, components: &Components, name: Name) -> Option<Match<'_>> {
        match self {
            Leaf::Element(id) => components.substitute(*id, name).map(Match::Element),
            Leaf::Wildcard(wildcard) => wildcard
                .namespaces
                .allow(name.namespace)
                .then_some(Match::Wildcard(wildcard)),
        }
    }
}

/// `anyType` allows anything, and checks what it knows.
pub(super) fn anything() -> Particle {
    Particle {
        min: 0,
        max: None,
        term: Term::Leaf(Leaf::Wildcard(Wildcard {
            namespaces: super::components::Namespaces::Any,
            process: Process::Lax,
        })),
    }
}

/// A name in a document, which the schema may not have
pub(super) fn find_name(components: &Components, namespace: &str, local: &str) -> Name {
    Name {
        namespace: match namespace {
            "" => Symbol::EMPTY,
            _ => components.symbols.find(namespace),
        },
        local: components.symbols.find(local),
    }
}
