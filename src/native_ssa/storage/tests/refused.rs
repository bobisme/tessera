//! Functions that exactly one rule of the verifier refuses, each beside one that
//! differs only there and is accepted. Without its rule each of them passed the
//! tests that existed before (bn-3ngtg).
//!
//! One rule has no such function. `State::redefine` drops what is known about
//! the bounds of a value that is defined again. The join would drop it anyway:
//! before the first run of the block that defines a value nothing is known about
//! it, that path enters the block too, and a join keeps only what holds on every
//! path. The rule still says what is meant.
use super::*;
use crate::native_ssa::{builder::Builder, bytes, sequence, text};

const OWNED: ResultMode = ResultMode::Allocate {
    owner: Owner::Unique,
    length: None,
};

/// A function without results that can call any helper of the fixture.
fn define(
    f: &mut Fixture,
    params: &[(Type, Param)],
    body: impl FnOnce(&mut Builder<'_>, BlockId, &[ValueId]) -> Result<(), Error>,
) {
    returning(f, params, &[], body);
}

fn returning(
    f: &mut Fixture,
    params: &[(Type, Param)],
    results: &[(Type, ResultMode)],
    body: impl FnOnce(&mut Builder<'_>, BlockId, &[ValueId]) -> Result<(), Error>,
) {
    let (types, modes) = params.iter().cloned().unzip();
    let (result_types, result_modes) = results.iter().cloned().unzip();
    let id = f.declare("f", types, result_types, modes, result_modes, false);
    f.module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let params = b.params(entry)?.to_vec();
            body(b, entry, &params)
        })
        .unwrap();
}

fn problem(f: &Fixture) -> Option<StorageProblem> {
    f.verify().err().map(|error| error.kind)
}

fn call(
    b: &mut Builder<'_>,
    at: BlockId,
    callee: FunctionId,
    args: &[ValueId],
) -> Result<(), Error> {
    b.emit(at, Op::Call(callee, args.to_vec()), plain())
        .map(drop)
}

fn jump(b: &mut Builder<'_>, at: BlockId, to: BlockId, args: &[ValueId]) -> Result<(), Error> {
    end(b, at, Terminator::Jump(Edge::new(to, args.to_vec())))
}

/// Load `buffer[index]` where `index compare len` holds, or on every path.
fn guarded_load(compare: Compare, holds: bool, both: bool) -> Option<StorageProblem> {
    let mut f = Fixture::default();
    let params = [(BUFFER, Param::Read), (Type::I64, Param::Scalar)];
    let mut expected = None;
    define(&mut f, &params, |b, entry, params| {
        let [buffer, index] = *params else {
            unreachable!()
        };
        expected = Some(StorageProblem::UnprovenBounds { buffer, index });
        let [upper, load, done] = [(); 3].map(|()| b.block(&[], plain()).unwrap());
        let zero = one(b, entry, Op::Const(Constant::I64(0)))?;
        let negative = one(b, entry, Op::Compare(Compare::Lt, index, zero))?;
        let edge = |to| Edge::new(to, []);
        end(
            b,
            entry,
            Terminator::Branch(negative, edge(done), edge(upper)),
        )?;
        let len = one(b, upper, Op::Len(buffer))?;
        let known = one(b, upper, Op::Compare(compare, index, len))?;
        let other = if both { load } else { done };
        let (yes, no) = if holds { (load, other) } else { (other, load) };
        end(b, upper, Terminator::Branch(known, edge(yes), edge(no)))?;
        one(b, load, Op::Load(buffer, index))?;
        jump(b, load, done, &[])?;
        end(b, done, Terminator::Return(vec![]))
    });
    let found = problem(&f);
    assert!(found.is_none() || found == expected, "{found:?}");
    found
}

/// A bound counts after a join only if every path has shown it, whichever path
/// the verifier takes first.
#[test]
fn a_bound_does_not_survive_a_path_without_it() {
    for (compare, holds) in [(Compare::Lt, true), (Compare::Ge, false)] {
        assert_eq!(guarded_load(compare, holds, false), None, "{compare:?}");
        assert!(guarded_load(compare, holds, true).is_some(), "{compare:?}");
    }
}

/// An index that can equal the length reads past the end.
#[test]
fn an_index_up_to_the_length_is_not_below_it() {
    for (compare, holds) in [(Compare::Le, true), (Compare::Gt, false)] {
        assert!(guarded_load(compare, holds, false).is_some(), "{compare:?}");
    }
}

/// A length counts after a join only if every path has the same.
#[test]
fn a_length_does_not_survive_a_path_with_another() {
    for (lengths, admitted) in [([2, 2], true), ([2, 1], false), ([1, 2], false)] {
        let mut f = Fixture::default();
        let release = f.release(Owner::Unique);
        let mut allocate = |name, length| {
            let owned = ResultMode::Allocate {
                owner: Owner::Unique,
                length: Some(length),
            };
            f.declare(name, vec![], vec![BUFFER], vec![], vec![owned], false)
        };
        let allocate = [
            allocate("first", lengths[0]),
            allocate("second", lengths[1]),
        ];
        let mut expected = None;
        define(
            &mut f,
            &[(Type::BOOL, Param::Scalar)],
            |b, entry, params| {
                let arms = [(); 2].map(|()| b.block(&[], plain()).unwrap());
                let join = b.block(&[BUFFER], plain())?;
                let [yes, no] = arms.map(|arm| Edge::new(arm, []));
                end(b, entry, Terminator::Branch(params[0], yes, no))?;
                for (arm, allocate) in arms.into_iter().zip(allocate) {
                    let made = one(b, arm, Op::Call(allocate, vec![]))?;
                    jump(b, arm, join, &[made])?;
                }
                let buffer = b.params(join)?[0];
                let index = one(b, join, Op::Const(Constant::I64(1)))?;
                expected = Some(StorageProblem::UnprovenBounds { buffer, index });
                one(b, join, Op::Load(buffer, index))?;
                call(b, join, release, &[buffer])?;
                end(b, join, Terminator::Return(vec![]))
            },
        );
        assert_eq!(problem(&f), expected.filter(|_| !admitted), "{lengths:?}");
    }
}

/// The helpers for one text that the function owns, and views of it.
struct Texts {
    allocate: FunctionId,
    release: FunctionId,
    view: FunctionId,
    read: FunctionId,
}

fn texts(f: &mut Fixture) -> Texts {
    let mut declare = |name, params: Vec<Param>, results: Vec<ResultMode>| {
        let types = |count| vec![Type::TEXT; count];
        f.declare(
            name,
            types(params.len()),
            types(results.len()),
            params,
            results,
            false,
        )
    };
    Texts {
        allocate: declare("allocate", vec![], vec![text::OWNED_TEXT]),
        release: declare("release", vec![Param::Release(Owner::Unique)], vec![]),
        view: declare("view", vec![Param::Read], vec![ResultMode::View(0)]),
        read: declare("read", vec![Param::Read], vec![]),
    }
}

const CHOICE: (Type, Param) = (Type::BOOL, Param::Scalar);
const TEXT: (Type, Param) = (Type::TEXT, Param::Read);

/// Branch to a block with one text, in the order that `swapped` says.
fn meet(
    b: &mut Builder<'_>,
    at: BlockId,
    choice: ValueId,
    [first, second]: [ValueId; 2],
    swapped: bool,
) -> Result<(BlockId, ValueId), Error> {
    let join = b.block(&[Type::TEXT], plain())?;
    let [yes, no] = if swapped {
        [second, first]
    } else {
        [first, second]
    };
    let [yes, no] = [yes, no].map(|value| Edge::new(join, [value]));
    end(b, at, Terminator::Branch(choice, yes, no))?;
    let joined = b.params(join)?[0];
    Ok((join, joined))
}

/// A text that is constant on one path only does not leave as a constant.
#[test]
fn a_constant_does_not_survive_a_path_with_a_view() {
    for swapped in [false, true] {
        for (mode, admitted) in [(ResultMode::View(1), true), (ResultMode::Constant, false)] {
            let mut f = Fixture::default();
            let mut expected = None;
            returning(
                &mut f,
                &[CHOICE, TEXT],
                &[(Type::TEXT, mode)],
                |b, entry, params| {
                    let empty = one(b, entry, Op::EmptyText)?;
                    let (join, joined) = meet(b, entry, params[0], [params[1], empty], swapped)?;
                    expected = Some(StorageProblem::EscapingView(joined));
                    end(b, join, Terminator::Return(vec![joined]))
                },
            );
            assert_eq!(
                problem(&f),
                expected.filter(|_| !admitted),
                "{mode:?} {swapped}"
            );
        }
    }
}

/// A text that can view a local owner on one path dies with that owner. If it
/// counted as one that lives as long as the function, a choice between it and an
/// argument would too, and could be read after the release.
#[test]
fn a_text_that_views_an_owner_on_one_path_dies_with_it() {
    for swapped in [false, true] {
        for chosen in [false, true] {
            let mut f = Fixture::default();
            let texts = texts(&mut f);
            let mut expected = None;
            define(&mut f, &[CHOICE, TEXT], |b, entry, params| {
                let owner = one(b, entry, Op::Call(texts.allocate, vec![]))?;
                let part = one(b, entry, Op::Call(texts.view, vec![owner]))?;
                let empty = one(b, entry, Op::EmptyText)?;
                let (join, joined) = meet(b, entry, params[0], [part, empty], swapped)?;
                if !chosen {
                    call(b, join, texts.read, &[joined])?;
                    call(b, join, texts.release, &[owner])?;
                    return end(b, join, Terminator::Return(vec![]));
                }
                let choice = one(b, join, Op::Select(params[0], joined, params[1]))?;
                expected = Some(StorageProblem::AmbiguousView(choice));
                call(b, join, texts.release, &[owner])?;
                call(b, join, texts.read, &[choice])?;
                end(b, join, Terminator::Return(vec![]))
            });
            assert_eq!(problem(&f), expected, "{swapped} {chosen}");
        }
    }
}

/// A choice between two owners would outlive both.
#[test]
fn a_choice_between_two_owners_is_refused() {
    let mut f = Fixture::default();
    let texts = texts(&mut f);
    let mut expected = None;
    define(&mut f, &[CHOICE], |b, entry, params| {
        let a = one(b, entry, Op::Call(texts.allocate, vec![]))?;
        let c = one(b, entry, Op::Call(texts.allocate, vec![]))?;
        let choice = one(b, entry, Op::Select(params[0], a, c))?;
        expected = Some(StorageProblem::AmbiguousView(choice));
        call(b, entry, texts.release, &[a])?;
        call(b, entry, texts.release, &[c])?;
        call(b, entry, texts.read, &[choice])?;
        end(b, entry, Terminator::Return(vec![]))
    });
    assert_eq!(problem(&f), expected);
}

/// The result of a choice is for reading, whatever it chooses between. If it were
/// not, a store would still be refused, because the buffer has another name.
#[test]
fn a_choice_is_not_writable() {
    for through_choice in [false, true] {
        let mut f = Fixture::default();
        let allocate = f.alloc(Owner::Unique);
        let release = f.release(Owner::Unique);
        let mut expected = None;
        define(&mut f, &[CHOICE], |b, entry, params| {
            let index = one(b, entry, Op::Const(Constant::I64(1)))?;
            let buffer = one(b, entry, Op::Call(allocate, vec![index]))?;
            let target = if through_choice {
                let choice = one(b, entry, Op::Select(params[0], buffer, buffer))?;
                expected = Some(StorageProblem::NotWritable(choice));
                choice
            } else {
                buffer
            };
            b.emit(entry, Op::Store(target, index, index), plain())?;
            call(b, entry, release, &[buffer])?;
            end(b, entry, Terminator::Return(vec![]))
        });
        assert_eq!(problem(&f), expected);
    }
}

/// An edge that moves an owner may not also pass a view of it: the new name of
/// the view would not die with the new name of the owner.
#[test]
fn an_edge_does_not_pass_a_view_beside_its_owner() {
    for beside in [false, true] {
        let mut f = Fixture::default();
        let texts = texts(&mut f);
        let mut expected = None;
        define(&mut f, &[TEXT], |b, entry, params| {
            let owner = one(b, entry, Op::Call(texts.allocate, vec![]))?;
            let part = one(b, entry, Op::Call(texts.view, vec![owner]))?;
            let next = b.block(&[Type::TEXT, Type::TEXT], plain())?;
            jump(
                b,
                entry,
                next,
                &[owner, if beside { part } else { params[0] }],
            )?;
            let [owner, part] = *b.params(next)? else {
                unreachable!()
            };
            if beside {
                expected = Some(StorageProblem::Aliasing(part));
            }
            call(b, next, texts.release, &[owner])?;
            call(b, next, texts.read, &[part])?;
            end(b, next, Terminator::Return(vec![]))
        });
        assert_eq!(problem(&f), expected);
    }
}

/// Words can be written, and then nothing else may name them. So their views end
/// when their owner moves, and a store afterwards is good. Text cannot be
/// written, and its views follow it; see `moved_view`.
#[test]
fn a_view_of_words_ends_when_its_owner_moves() {
    let late = moved_view(BUFFER, BUFFER, sequence::OWNED, false);
    assert!(matches!(
        problem(&late),
        Some(StorageProblem::DeadBuffer(_))
    ));
    assert_eq!(
        problem(&moved_view(Type::BYTES, Type::BYTES, bytes::OWNED, false)),
        None
    );
    for moves in [true, false] {
        let mut f = Fixture::default();
        let allocate = f.alloc(Owner::Unique);
        let release = f.release(Owner::Unique);
        let view = f.view();
        let mut expected = None;
        define(&mut f, &[], |b, entry, _| {
            let index = one(b, entry, Op::Const(Constant::I64(1)))?;
            let buffer = one(b, entry, Op::Call(allocate, vec![index]))?;
            one(b, entry, Op::Call(view, vec![buffer]))?;
            let next = b.block(if moves { &[BUFFER] } else { &[] }, plain())?;
            let owners = [buffer];
            jump(b, entry, next, if moves { &owners } else { &[] })?;
            let buffer = b.params(next)?.first().copied().unwrap_or(buffer);
            if !moves {
                expected = Some(StorageProblem::Aliasing(buffer));
            }
            b.emit(next, Op::Store(buffer, index, index), plain())?;
            call(b, next, release, &[buffer])?;
            end(b, next, Terminator::Return(vec![]))
        });
        assert_eq!(problem(&f), expected);
    }
}

/// Returning a view as an owner would hand out a part and lose the whole.
#[test]
fn a_part_does_not_leave_as_an_owner() {
    for part in [false, true] {
        let mut f = Fixture::default();
        let texts = texts(&mut f);
        let mut expected = None;
        returning(&mut f, &[], &[(Type::TEXT, OWNED)], |b, entry, _| {
            let owner = one(b, entry, Op::Call(texts.allocate, vec![]))?;
            let view = one(b, entry, Op::Call(texts.view, vec![owner]))?;
            if part {
                expected = Some(StorageProblem::EscapingView(view));
            }
            end(
                b,
                entry,
                Terminator::Return(vec![if part { view } else { owner }]),
            )
        });
        assert_eq!(problem(&f), expected);
    }
}

/// An external helper that takes owners gives as many back, of the same type.
#[test]
fn a_helper_gives_back_every_owner_that_it_takes() {
    let texts = |count| vec![Type::TEXT; count];
    for (results, admitted) in [
        (texts(2), true),
        (texts(1), false),
        (texts(0), false),
        (vec![Type::TEXT, BUFFER], false),
    ] {
        let mut f = Fixture::default();
        let modes = vec![OWNED; results.len()];
        let taken = vec![Param::Take(Owner::Unique); 2];
        f.declare("both", texts(2), results.clone(), taken, modes, false);
        let refused = matches!(problem(&f), Some(StorageProblem::InvalidContract(_)));
        assert_eq!(refused, !admitted, "{results:?}");
    }
}
