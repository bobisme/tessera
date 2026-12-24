//! Check language ownership before execution. The scalar evaluator may retain
//! shared representations in SSA slots; only a live place can use a resource.
//! The provider registries own the underlying resources until scope cleanup.

use super::{
    Block, Kind, Plan, ScalarOp, Sum, TextOp,
    network::Resources,
    patterns::Projection,
    streams::{self, StreamOp},
};
use crate::modules::{ChannelOp, HostOp, NetworkOp, TaskOp, variants::LinkedTypes};
use std::{collections::BTreeSet, ops::Range};

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Field {
    Product(usize),
    Payload(usize),
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    root: usize,
    path: Vec<Field>,
}

impl Place {
    fn overlaps(&self, other: &Self) -> bool {
        self.root == other.root
            && (self.path.starts_with(&other.path) || other.path.starts_with(&self.path))
    }
}

type Moves = BTreeSet<Place>;

pub(super) fn check(plan: &Plan, linked: &LinkedTypes) -> Result<(), String> {
    let resources = Resources::new(linked, |kind| {
        matches!(kind, Kind::OwnedFile | Kind::NetHandle | Kind::Stream(..))
    });
    let tracked = |kind: &Kind| resources.contains(kind);
    if plan.inputs.iter().any(tracked) {
        return Err("affine resources cannot cross an entry boundary".into());
    }
    let mut places: Vec<Option<Place>> = vec![None];
    for (i, step) in plan.steps.iter().enumerate() {
        let kind = &plan.slots[i + 1];
        if !tracked(kind) {
            places.push(None);
            continue;
        }
        let invalid_stream = match kind {
            Kind::Stream(item, error) => tracked(item) || tracked(error),
            _ => kind.contains_resource(linked, |kind| matches!(kind, Kind::Stream(..))),
        };
        if invalid_stream {
            return Err(format!(
                "line {}: a Stream cannot contain affine values or be stored inside another value",
                step.line
            ));
        }
        let projection = match &step.op {
            ScalarOp::Field(key) | ScalarOp::MatchProject(Projection::Field(key)) => Some(
                Field::Product(plan.slots[step.src].field(key).expect("checked field").0),
            ),
            ScalarOp::MatchProject(Projection::Payload(_, index)) => Some(Field::Payload(*index)),
            ScalarOp::MatchProject(Projection::SumPayload(_)) => Some(Field::Payload(0)),
            _ => None,
        };
        let place = if let Some(field) = projection {
            let mut place = places[step.src].clone().expect("affine projection base");
            place.path.push(field);
            place
        } else if matches!(step.op, ScalarOp::Ascribe(..) | ScalarOp::ToSeq)
            && let Some(source) = &places[step.src]
        {
            source.clone()
        } else {
            Place {
                root: i + 1,
                path: vec![],
            }
        };
        places.push(Some(place));
    }
    if plan.output_kinds.iter().any(tracked)
        || plan.outputs.iter().any(|(_, id)| places[*id].is_some())
    {
        return Err("affine resources cannot cross an entry boundary".into());
    }
    if places.iter().any(Option::is_some) {
        Check { plan, places }.steps(0..plan.steps.len(), 0, &mut Moves::new())?;
    }
    Ok(())
}

struct Check<'a> {
    plan: &'a Plan,
    places: Vec<Option<Place>>,
}

impl Check<'_> {
    fn error(&self, i: usize, message: &str) -> String {
        let step = &self.plan.steps[i];
        format!("line {}: {} {message}", step.line, step.op.name())
    }

    fn live(&self, i: usize, id: usize, moves: &Moves) -> Result<Option<&Place>, String> {
        let place = self.places[id].as_ref();
        if let Some(place) = place
            && moves
                .range(
                    Place {
                        root: place.root,
                        path: vec![],
                    }..,
                )
                .take_while(|old| old.root == place.root)
                .any(|old| place.overlaps(old))
        {
            return Err(self.error(i, "uses an affine value that has already moved"));
        }
        Ok(place)
    }

    fn take(&self, i: usize, id: usize, floor: usize, moves: &mut Moves) -> Result<(), String> {
        if let Some(place) = self.live(i, id, moves)? {
            if place.root <= floor {
                return Err(self.error(
                    i,
                    "cannot move an affine capture in a repeated callback, guard or contract",
                ));
            }
            moves.insert(place.clone());
        }
        Ok(())
    }

    fn block(
        &self,
        i: usize,
        block: &Block,
        floor: usize,
        take_result: bool,
        moves: &mut Moves,
    ) -> Result<(), String> {
        self.steps(block.steps.clone(), floor, moves)?;
        if take_result {
            self.take(i, block.result, floor, moves)?;
        }
        // Slots defined within the block cannot be used by later iterations
        // or sibling blocks. Match guard bindings are read-only places.
        moves.retain(|place| place.root <= block.steps.start);
        Ok(())
    }

    fn steps(&self, range: Range<usize>, floor: usize, moves: &mut Moves) -> Result<(), String> {
        for i in self.plan.block_steps(range) {
            let step = &self.plan.steps[i];
            let src = step.src;
            let op = &step.op;
            match op {
                ScalarOp::Origin(_)
                    if self.places[src].is_some() || self.places[i + 1].is_some() =>
                {
                    return Err(self.error(i, "origin operations cannot copy affine values"));
                }
                ScalarOp::Origin(super::origins::Op::Scope { body, .. }) => {
                    // Each scope runs its callback at most once. Captured moves
                    // remain consumed even if tenant validation can skip it.
                    self.block(i, body, floor, true, moves)?;
                }
                ScalarOp::Select { arms, .. } => {
                    let mut joined = moves.clone();
                    for arm in arms {
                        let mut branch = moves.clone();
                        self.block(i, arm, floor, true, &mut branch)?;
                        joined.extend(branch);
                    }
                    *moves = joined;
                }
                ScalarOp::Match(branch) => {
                    self.live(i, src, moves)?;
                    let mut joined = moves.clone();
                    for [guard, body] in branch.blocks.as_chunks::<2>().0 {
                        let mut arm = moves.clone();
                        self.block(i, guard, floor.max(guard.steps.start), false, &mut arm)?;
                        self.block(i, body, floor, true, &mut arm)?;
                        joined.extend(arm);
                    }
                    *moves = joined;
                }
                ScalarOp::Map { body, parallel, .. } => {
                    if *parallel && (self.places[src].is_some() || self.captures(body)) {
                        return Err(self.error(i, "cannot send or capture an affine value"));
                    }
                    self.take(i, src, floor, moves)?;
                    self.block(i, body, floor.max(body.steps.start), true, moves)?;
                }
                ScalarOp::TryFold { seed, body, .. } => {
                    self.take(i, src, floor, moves)?;
                    self.take(i, *seed, floor, moves)?;
                    self.block(i, body, floor.max(body.steps.start), true, moves)?;
                }
                ScalarOp::Repeat(repeat) => {
                    self.take(i, src, floor, moves)?;
                    if let Some(seed) = repeat.seed {
                        if repeat.kind.collects() && self.places[seed].is_some() {
                            return Err(self.error(i, "cannot retain a history of affine states"));
                        }
                        self.take(i, seed, floor, moves)?;
                    }
                    let body = &repeat.body;
                    self.block(i, body, floor.max(body.steps.start), true, moves)?;
                }
                ScalarOp::Task(task @ (TaskOp::Spawn | TaskOp::Scope), Some(body)) => {
                    if self.places[body.result].is_some() {
                        return Err(
                            self.error(i, "cannot return an affine value outside its task scope")
                        );
                    }
                    if matches!(task, TaskOp::Spawn) && self.captures(body) {
                        return Err(self.error(i, "cannot capture an affine value; transfer an owned file through a file channel"));
                    }
                    self.block(i, body, floor, true, moves)?;
                }
                ScalarOp::TaskGroup(group) => {
                    for body in &group.bodies {
                        self.block(i, body, floor.max(body.steps.start), true, moves)?;
                    }
                }
                ScalarOp::TaskPair(pair) if pair.op.serves() => {
                    for body in &pair.blocks {
                        self.block(i, body, floor.max(body.steps.start), true, moves)?;
                    }
                }
                ScalarOp::TaskPair(pair) => {
                    let [body, release] = &pair.blocks;
                    if self.places[body.result].is_some() {
                        return Err(self.error(
                            i,
                            "cannot return an owned value, because release can still use it",
                        ));
                    }
                    self.block(i, body, floor, true, moves)?;
                    self.block(i, release, floor, true, moves)?;
                }
                ScalarOp::Contract { predicate, .. } => {
                    self.block(i, predicate, floor.max(predicate.steps.start), false, moves)?;
                }
                ScalarOp::MapErr { mapper, .. } => {
                    self.take(i, src, floor, moves)?;
                    self.block(i, mapper, floor, true, moves)?;
                }
                ScalarOp::WithFile { body, .. }
                | ScalarOp::Boundary(body)
                | ScalarOp::ExpectFailure { body, .. } => {
                    self.block(i, body, floor, true, moves)?;
                }
                ScalarOp::Logical { rhs, .. } => self.block(i, rhs, floor, false, moves)?,
                ScalarOp::Chain(links) => {
                    for link in links {
                        self.block(i, link, floor, false, moves)?;
                    }
                }
                ScalarOp::Stream(StreamOp::Unfold(region) | StreamOp::Map(region)) => {
                    let body = &region.body;
                    if self.captures(body)
                        || matches!(op, ScalarOp::Stream(StreamOp::Unfold(_)))
                            && self.places[src].is_some()
                    {
                        return Err(
                            self.error(i, "cannot capture an affine value in a stream callback")
                        );
                    }
                    self.take(i, src, floor, moves)?;
                    self.block(i, body, floor.max(body.steps.start), true, moves)?;
                }
                ScalarOp::Channel(ChannelOp::ReadFile, _)
                | ScalarOp::Host(
                    HostOp::Network(NetworkOp::Read | NetworkOp::Write | NetworkOp::Accept),
                    _,
                )
                | ScalarOp::Text(TextOp::Length | TextOp::IsOk, _) => {
                    self.live(i, src, moves)?;
                }
                ScalarOp::Channel(ChannelOp::Channel, Some(sample)) => {
                    if self.places[*sample].is_some() {
                        return Err(self.error(
                            i,
                            "cannot create an ordinary channel carrying affine values",
                        ));
                    }
                }
                ScalarOp::Channel(ChannelOp::Send, Some(item)) => {
                    self.take(i, *item, floor, moves)?
                }
                ScalarOp::Collection(_) | ScalarOp::Product(..) | ScalarOp::Construct(..) => {
                    for id in op.operands() {
                        self.take(i, id, floor, moves)?;
                    }
                }
                ScalarOp::Sum(Sum::GetOr(fallback)) => {
                    self.take(i, src, floor, moves)?;
                    self.take(i, *fallback, floor, moves)?;
                }
                ScalarOp::Sum(Sum::Some | Sum::Ok | Sum::Err | Sum::Propagate | Sum::Discard)
                | ScalarOp::Transition { .. }
                | ScalarOp::Text(
                    TextOp::Index
                    | TextOp::Slice
                    | TextOp::Stack
                    | TextOp::SortBy
                    | TextOp::Reverse,
                    _,
                )
                | ScalarOp::Host(
                    HostOp::Network(NetworkOp::Close | NetworkOp::Receive | NetworkOp::Respond),
                    _,
                )
                | ScalarOp::Stream(
                    StreamOp::Take(_) | StreamOp::Cancel | StreamOp::WordFrequencies(_),
                ) => {
                    self.take(i, src, floor, moves)?;
                }
                ScalarOp::Text(TextOp::ConcatSeq | TextOp::Filter, _) => {
                    for id in std::iter::once(src).chain(op.operands()) {
                        self.take(i, id, floor, moves)?;
                    }
                }
                ScalarOp::Argument(_)
                | ScalarOp::Constant(..)
                | ScalarOp::Sum(Sum::None)
                | ScalarOp::Ascribe(..)
                | ScalarOp::ToSeq
                | ScalarOp::Field(_)
                | ScalarOp::MatchProject(_)
                | ScalarOp::MapErrInput
                | ScalarOp::PairInput(_)
                | ScalarOp::MapItem
                | ScalarOp::FoldItem
                | ScalarOp::FoldState
                | ScalarOp::LoopInput { .. }
                | ScalarOp::Stream(StreamOp::Item | StreamOp::State) => {}
                _ => {
                    if std::iter::once(src)
                        .chain(op.operands())
                        .any(|id| self.places[id].is_some())
                    {
                        return Err(self.error(i, "does not support affine operands"));
                    }
                }
            }
        }
        Ok(())
    }

    fn captures(&self, body: &Block) -> bool {
        streams::captures(body, &self.plan.steps[body.steps.clone()])
            .any(|id| self.places[id].is_some())
    }
}
