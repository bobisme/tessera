use super::*;
use crate::FailureClass;
use crate::native_ssa::tests::{end, one, plain};

mod refused;

const BUFFER: Type = Type::Buffer(Scalar::I64);

#[test]
fn optional_text_checks_presence_and_rejects_a_duplicate_partial_move() {
    let mut f = Fixture::default();
    let owner = Owner::Unique;
    let id = f.declare(
        "publish",
        vec![Type::TEXT],
        vec![Type::TEXT, Type::TEXT, Type::BOOL, Type::BOOL],
        vec![Param::Take(owner)],
        vec![
            ResultMode::OptionalText { present: 2 },
            ResultMode::OptionalText { present: 3 },
            ResultMode::Scalar,
            ResultMode::Scalar,
        ],
        false,
    );
    f.module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let input = b.params(entry)?[0];
            let present = one(b, entry, Op::Const(Constant::Bool(true)))?;
            let absent = one(b, entry, Op::Const(Constant::Bool(false)))?;
            let empty = one(b, entry, Op::EmptyText)?;
            end(
                b,
                entry,
                Terminator::Return(vec![input, empty, present, absent]),
            )
        })
        .unwrap();
    f.verify().unwrap();
    let block = &mut f.body(id).blocks[0];
    let Terminator::Return(values) = &mut block.exit.as_mut().unwrap().term else {
        unreachable!()
    };
    values[1] = values[0];
    assert!(matches!(
        f.verify().unwrap_err().kind,
        StorageProblem::InvalidContract(_)
    ));
    let Terminator::Return(values) = &mut f.body(id).blocks[0].exit.as_mut().unwrap().term else {
        unreachable!()
    };
    values[3] = values[2];
    assert!(matches!(
        f.verify().unwrap_err().kind,
        StorageProblem::DuplicateTransfer(_)
    ));
}

#[test]
fn empty_span_padding_is_not_a_publishable_owner() {
    let mut f = Fixture::default();
    let id = f.declare(
        "pad",
        vec![BUFFER],
        vec![BUFFER],
        vec![Param::Take(Owner::Unique)],
        vec![ResultMode::Allocate {
            owner: Owner::Unique,
            length: None,
        }],
        false,
    );
    f.module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let input = b.params(entry)?[0];
            one(b, entry, Op::EmptySpan)?;
            end(b, entry, Terminator::Return(vec![input]))
        })
        .unwrap();
    f.verify().unwrap();
    let block = &mut f.body(id).blocks[0];
    let padding = block.instructions[0].results[0];
    block.exit.as_mut().unwrap().term = Terminator::Return(vec![padding]);
    assert!(f.verify().is_err());
}

#[test]
fn checked_call_transfers_only_owners_accepted_by_the_callee() {
    let mut f = Fixture::default();
    let release = f.release(Owner::Unique);
    let callee = f.declare(
        "callee",
        vec![BUFFER],
        vec![],
        vec![Param::Take(Owner::Unique)],
        vec![],
        true,
    );
    let site = f
        .module
        .add_failure_site(FailureSite {
            class: FailureClass::Arithmetic,
            operation: "test".into(),
            message: None,
            origin: None,
        })
        .unwrap();
    f.module
        .define(callee, plain(), |b| {
            let entry = b.entry();
            b.emit(entry, Op::Call(release, vec![b.params(entry)?[0]]), plain())?;
            end(b, entry, Terminator::Fail { site, lane: None })
        })
        .unwrap();
    let caller = f.declare(
        "caller",
        vec![BUFFER],
        vec![],
        vec![Param::Take(Owner::Unique)],
        vec![],
        true,
    );
    f.module
        .define(caller, plain(), |b| {
            let entry = b.entry();
            let success = b.block(&[], plain())?;
            end(
                b,
                entry,
                Terminator::TryCall {
                    callee,
                    args: b.params(entry)?.to_vec(),
                    success,
                    cleanup: None,
                    sites: None,
                },
            )?;
            end(b, success, Terminator::Return(vec![]))
        })
        .unwrap();
    f.verify().unwrap();
    f.contracts.get_mut(&caller).unwrap().params[0] = Param::Read;
    assert!(matches!(
        f.verify().unwrap_err().kind,
        StorageProblem::NotOwner(_)
    ));
}

#[derive(Default)]
struct Fixture {
    module: Module,
    contracts: Contracts,
}

impl Fixture {
    fn declare(
        &mut self,
        name: &str,
        params: Vec<Type>,
        results: Vec<Type>,
        modes: Vec<Param>,
        result_modes: Vec<ResultMode>,
        can_fail: bool,
    ) -> FunctionId {
        let id = self
            .module
            .declare(
                name,
                Signature {
                    params,
                    results,
                    effects: [Effect::Host, Effect::ReadMemory, Effect::WriteMemory].into(),
                    can_fail,
                },
            )
            .unwrap();
        self.contracts.insert(
            id,
            Contract {
                params: modes,
                results: result_modes,
            },
        );
        id
    }

    fn alloc(&mut self, owner: Owner) -> FunctionId {
        self.declare(
            "allocate",
            vec![Type::I64],
            vec![BUFFER],
            vec![Param::Scalar],
            vec![ResultMode::Allocate {
                owner,
                length: Some(2),
            }],
            false,
        )
    }

    fn release(&mut self, owner: Owner) -> FunctionId {
        self.declare(
            "release",
            vec![BUFFER],
            vec![],
            vec![Param::Release(owner)],
            vec![],
            false,
        )
    }

    fn view(&mut self) -> FunctionId {
        self.declare(
            "subview",
            vec![BUFFER],
            vec![BUFFER],
            vec![Param::Read],
            vec![ResultMode::View(0)],
            false,
        )
    }

    fn verify(&self) -> Result<StorageVerified<'_>, StorageError> {
        self.module
            .verify()
            .unwrap()
            .verify_storage(&self.contracts)
    }

    fn body(&mut self, function: FunctionId) -> &mut Body {
        self.module.functions[function.0].body.as_mut().unwrap()
    }
}

#[test]
fn branch_specific_cleanup_and_owned_join() {
    let mut f = Fixture::default();
    let alloc = f.alloc(Owner::Unique);
    let release = f.release(Owner::Unique);
    let id = f.declare(
        "choose",
        vec![Type::BOOL],
        vec![BUFFER],
        vec![Param::Scalar],
        vec![ResultMode::Allocate {
            owner: Owner::Unique,
            length: None,
        }],
        false,
    );
    f.module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let cond = b.params(entry)?[0];
            let len = one(b, entry, Op::Const(Constant::I64(2)))?;
            let first = one(b, entry, Op::Call(alloc, vec![len]))?;
            let replace = b.block(&[], plain())?;
            let keep = b.block(&[], plain())?;
            let join = b.block(&[BUFFER], plain())?;
            end(
                b,
                entry,
                Terminator::Branch(cond, Edge::new(replace, []), Edge::new(keep, [])),
            )?;
            b.emit(replace, Op::Call(release, vec![first]), plain())?;
            let second = one(b, replace, Op::Call(alloc, vec![len]))?;
            end(b, replace, Terminator::Jump(Edge::new(join, [second])))?;
            end(b, keep, Terminator::Jump(Edge::new(join, [first])))?;
            end(b, join, Terminator::Return(b.params(join)?.to_vec()))
        })
        .unwrap();
    let checked = f.verify().unwrap();
    assert_eq!(checked.ssa().functions.len(), 3);
    assert!(checked.contracts().contains_key(&id));

    f.body(id).blocks[1].instructions.remove(0);
    let err = f.verify().unwrap_err();
    assert_eq!(err.kind, StorageProblem::JoinOwners(BlockId(id, 3)));
    // The path that arrives second is named.
    assert_eq!(err.location.block, Some(BlockId(id, 1)));
}

#[test]
fn failure_exit_must_release_and_views_die_with_the_root() {
    let mut f = Fixture::default();
    let alloc = f.alloc(Owner::Shared);
    let view = f.view();
    let release = f.release(Owner::Shared);
    let id = f.declare(
        "cleanup",
        vec![Type::BOOL],
        vec![],
        vec![Param::Scalar],
        vec![],
        true,
    );
    let site = f
        .module
        .add_failure_site(FailureSite {
            class: FailureClass::Arithmetic,
            operation: "cleanup".into(),
            message: None,
            origin: None,
        })
        .unwrap();
    let (mut owner_id, mut view_id) = (None, None);
    f.module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let cond = b.params(entry)?[0];
            let len = one(b, entry, Op::Const(Constant::I64(2)))?;
            let owner = one(b, entry, Op::Call(alloc, vec![len]))?;
            let slice = one(b, entry, Op::Call(view, vec![owner]))?;
            owner_id = Some(owner);
            view_id = Some(slice);
            let ok = b.block(&[], plain())?;
            let fail = b.block(&[], plain())?;
            end(
                b,
                entry,
                Terminator::Branch(cond, Edge::new(ok, []), Edge::new(fail, [])),
            )?;
            one(b, ok, Op::Len(slice))?;
            b.emit(ok, Op::Call(release, vec![owner]), plain())?;
            end(b, ok, Terminator::Return(vec![]))?;
            b.emit(fail, Op::Call(release, vec![owner]), plain())?;
            end(b, fail, Terminator::Fail { site, lane: None })
        })
        .unwrap();
    f.verify().unwrap();
    let cleanup = f.body(id).blocks[2].instructions.remove(0);
    assert_eq!(
        f.verify().unwrap_err().kind,
        StorageProblem::LeakedOwner(owner_id.unwrap())
    );
    f.body(id).blocks[2].instructions.push(cleanup);

    f.body(id).blocks[1].instructions.swap(0, 1);
    let err = f.verify().unwrap_err();
    assert_eq!(err.kind, StorageProblem::DeadBuffer(view_id.unwrap()));
    assert_eq!(err.location, Location::instruction(BlockId(id, 1), 1));
}

#[test]
fn checked_call_failure_cannot_drop_a_caller_owned_buffer() {
    let mut f = Fixture::default();
    let alloc = f.alloc(Owner::Unique);
    let release = f.release(Owner::Unique);
    let leaf = f.declare("leaf", vec![], vec![], vec![], vec![], true);
    let caller = f.declare("caller", vec![], vec![], vec![], vec![], true);
    let site = f
        .module
        .add_failure_site(FailureSite {
            class: FailureClass::Arithmetic,
            operation: "leaf".into(),
            message: None,
            origin: None,
        })
        .unwrap();
    f.module
        .define(leaf, plain(), |b| {
            end(b, b.entry(), Terminator::Fail { site, lane: None })
        })
        .unwrap();
    let mut allocated = None;
    f.module
        .define(caller, plain(), |b| {
            let entry = b.entry();
            let len = one(b, entry, Op::Const(Constant::I64(2)))?;
            let owner = one(b, entry, Op::Call(alloc, vec![len]))?;
            allocated = Some(owner);
            let success = b.block(&[], plain())?;
            end(
                b,
                entry,
                Terminator::TryCall {
                    callee: leaf,
                    args: vec![],
                    success,
                    cleanup: None,
                    sites: None,
                },
            )?;
            b.emit(success, Op::Call(release, vec![owner]), plain())?;
            end(b, success, Terminator::Return(vec![]))
        })
        .unwrap();
    assert_eq!(
        f.verify().unwrap_err().kind,
        StorageProblem::LeakedOwner(allocated.unwrap())
    );
    let cleanup = f.body(caller).blocks[1].instructions.pop().unwrap();
    f.body(caller).blocks[0].instructions.push(cleanup);
    f.verify().unwrap();
}

#[test]
fn cleanup_releases_checked_call_results_in_reverse_acquisition_order() {
    let mut f = Fixture::default();
    let alloc = f.alloc(Owner::Unique);
    let release = f.release(Owner::Unique);
    let owned = ResultMode::Allocate {
        owner: Owner::Unique,
        length: None,
    };
    let leaf = f.declare(
        "leaf",
        vec![],
        vec![BUFFER; 3],
        vec![],
        vec![owned; 3],
        true,
    );
    let caller = f.declare("caller", vec![], vec![BUFFER], vec![], vec![owned], true);
    f.module
        .define(leaf, plain(), |b| {
            let entry = b.entry();
            let len = one(b, entry, Op::Const(Constant::I64(2)))?;
            let first = one(b, entry, Op::Call(alloc, vec![len]))?;
            let second = one(b, entry, Op::Call(alloc, vec![len]))?;
            let third = one(b, entry, Op::Call(alloc, vec![len]))?;
            end(b, entry, Terminator::Return(vec![third, second, first]))
        })
        .unwrap();
    let mut scopes = cleanup::ScopeEnds::new();
    f.module
        .define(caller, plain(), |b| {
            let entry = b.entry();
            let len = one(b, entry, Op::Const(Constant::I64(2)))?;
            let temporary = one(b, entry, Op::Call(alloc, vec![len]))?;
            scopes.insert(entry, vec![temporary]);
            let success = b.block(&[BUFFER; 3], plain())?;
            end(
                b,
                entry,
                Terminator::TryCall {
                    callee: leaf,
                    args: vec![],
                    success,
                    cleanup: None,
                    sites: None,
                },
            )?;
            end(b, success, Terminator::Return(vec![b.params(success)?[1]]))
        })
        .unwrap();
    let lowered = cleanup::insert(
        f.module.verify().unwrap(),
        &f.contracts,
        &[release],
        &scopes,
    )
    .unwrap();
    let body = lowered.functions[caller.0].body.as_ref().unwrap();
    let [entry, success] = body.blocks.as_slice() else {
        panic!("expected checked success block")
    };
    let [first, _, third] = success.params.as_slice() else {
        panic!("expected three checked results")
    };
    assert_eq!(
        entry.instructions.last().unwrap().op,
        Op::Call(release, entry.instructions[1].results.clone())
    );
    assert_eq!(
        success
            .instructions
            .iter()
            .map(|i| i.op.clone())
            .collect::<Vec<_>>(),
        vec![
            Op::Call(release, vec![*third]),
            Op::Call(release, vec![*first])
        ]
    );
    assert!(
        lowered.functions[leaf.0].body.as_ref().unwrap().blocks[0]
            .instructions
            .iter()
            .all(|i| !matches!(i.op, Op::Call(id, _) if id == release))
    );
}

#[test]
fn loop_carried_owners_swap_and_scratch_cannot_cross_feedback() {
    for owner in [Owner::Unique, Owner::Scratch] {
        let mut f = Fixture::default();
        let alloc = f.alloc(owner);
        let release = f.release(owner);
        let id = f.declare(
            "loop",
            vec![Type::BOOL],
            vec![],
            vec![Param::Scalar],
            vec![],
            false,
        );
        f.module
            .define(id, plain(), |b| {
                let entry = b.entry();
                let cond = b.params(entry)?[0];
                let len = one(b, entry, Op::Const(Constant::I64(2)))?;
                let first = one(b, entry, Op::Call(alloc, vec![len]))?;
                let second = one(b, entry, Op::Call(alloc, vec![len]))?;
                let header = b.block(&[BUFFER, BUFFER], plain())?;
                let done = b.block(&[], plain())?;
                end(
                    b,
                    entry,
                    Terminator::Jump(Edge::new(header, [first, second])),
                )?;
                let [left, right] = *b.params(header)? else {
                    unreachable!()
                };
                end(
                    b,
                    header,
                    Terminator::Branch(cond, Edge::new(header, [right, left]), Edge::new(done, [])),
                )?;
                b.emit(done, Op::Call(release, vec![left]), plain())?;
                b.emit(done, Op::Call(release, vec![right]), plain())?;
                end(b, done, Terminator::Return(vec![]))
            })
            .unwrap();
        let left = f.body(id).blocks[1].params[0];
        let right = f.body(id).blocks[1].params[1];
        if owner == Owner::Scratch {
            assert_eq!(
                f.verify().unwrap_err().kind,
                StorageProblem::ScratchBackedge(left)
            );
        } else {
            f.verify().unwrap();
            let Terminator::Branch(_, edge, _) =
                &mut f.body(id).blocks[1].exit.as_mut().unwrap().term
            else {
                unreachable!()
            };
            edge.args[1] = right;
            assert_eq!(
                f.verify().unwrap_err().kind,
                StorageProblem::DuplicateTransfer(right)
            );
        }
    }
}

#[test]
fn rejects_returned_borrows_and_scratch_and_duplicate_transfers() {
    let mut f = Fixture::default();
    let alloc = f.alloc(Owner::Unique);
    let view = f.view();
    let id = f.declare(
        "return_owned",
        vec![BUFFER],
        vec![BUFFER, BUFFER],
        vec![Param::Read],
        vec![
            ResultMode::Allocate {
                owner: Owner::Unique,
                length: None
            };
            2
        ],
        false,
    );
    f.module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let input = b.params(entry)?[0];
            let len = one(b, entry, Op::Const(Constant::I64(2)))?;
            let own = one(b, entry, Op::Call(alloc, vec![len]))?;
            one(b, entry, Op::Call(view, vec![input]))?;
            let other = one(b, entry, Op::Call(alloc, vec![len]))?;
            end(b, entry, Terminator::Return(vec![own, other]))
        })
        .unwrap();
    f.verify().unwrap();
    let block = &mut f.body(id).blocks[0];
    let view_id = block.instructions[2].results[0];
    let Terminator::Return(results) = &mut block.exit.as_mut().unwrap().term else {
        unreachable!()
    };
    let own = results[0];
    let other = results[1];
    results[1] = own;
    assert_eq!(
        f.verify().unwrap_err().kind,
        StorageProblem::DuplicateTransfer(own)
    );

    let Terminator::Return(results) = &mut f.body(id).blocks[0].exit.as_mut().unwrap().term else {
        unreachable!()
    };
    results[1] = view_id;
    assert_eq!(
        f.verify().unwrap_err().kind,
        StorageProblem::EscapingView(view_id)
    );

    let Terminator::Return(results) = &mut f.body(id).blocks[0].exit.as_mut().unwrap().term else {
        unreachable!()
    };
    results[1] = other;
    f.contracts.get_mut(&alloc).unwrap().results[0] = ResultMode::Allocate {
        owner: Owner::Scratch,
        length: Some(2),
    };
    assert_eq!(
        f.verify().unwrap_err().kind,
        StorageProblem::EscapingView(own)
    );
}

#[test]
fn constant_bounds_and_read_write_alias_rules() {
    let mut f = Fixture::default();
    let alloc = f.alloc(Owner::Unique);
    let release = f.release(Owner::Unique);
    let helper = f.declare(
        "pair",
        vec![BUFFER, BUFFER],
        vec![],
        vec![Param::Read, Param::Read],
        vec![],
        false,
    );
    let id = f.declare("stage", vec![], vec![], vec![], vec![], false);
    f.module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let len = one(b, entry, Op::Const(Constant::I64(2)))?;
            let last = one(b, entry, Op::Const(Constant::I64(1)))?;
            let buffer = one(b, entry, Op::Call(alloc, vec![len]))?;
            b.emit(entry, Op::Store(buffer, last, len), plain())?;
            b.emit(entry, Op::Call(helper, vec![buffer, buffer]), plain())?;
            b.emit(entry, Op::Call(release, vec![buffer]), plain())?;
            end(b, entry, Terminator::Return(vec![]))
        })
        .unwrap();
    f.verify().unwrap();
    let block = &mut f.body(id).blocks[0];
    let buffer = block.instructions[2].results[0];
    let index = block.instructions[1].results[0];
    block.instructions[1].op = Op::Const(Constant::I64(2));
    assert_eq!(
        f.verify().unwrap_err().kind,
        StorageProblem::UnprovenBounds { buffer, index }
    );
    f.body(id).blocks[0].instructions[1].op = Op::Const(Constant::I64(1));
    f.contracts.get_mut(&helper).unwrap().params[0] = Param::Write;
    assert_eq!(
        f.verify().unwrap_err().kind,
        StorageProblem::Aliasing(buffer)
    );
    f.contracts.remove(&helper);
    assert_eq!(
        f.verify().unwrap_err().kind,
        StorageProblem::MissingContract(helper)
    );
}

#[test]
fn distinct_read_views_may_share_a_root_but_cannot_alias_staging() {
    let mut f = Fixture::default();
    let alloc = f.alloc(Owner::Unique);
    let release = f.release(Owner::Unique);
    let subview = f.view();
    let kernel = f.declare(
        "kernel",
        vec![BUFFER; 3],
        vec![],
        vec![Param::Write, Param::Read, Param::Read],
        vec![],
        false,
    );
    let id = f.declare("stage", vec![], vec![], vec![], vec![], false);
    f.module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let len = one(b, entry, Op::Const(Constant::I64(2)))?;
            let input = one(b, entry, Op::Call(alloc, vec![len]))?;
            let output = one(b, entry, Op::Call(alloc, vec![len]))?;
            let first = one(b, entry, Op::Call(subview, vec![input]))?;
            let second = one(b, entry, Op::Call(subview, vec![first]))?;
            b.emit(
                entry,
                Op::Call(kernel, vec![output, first, second]),
                plain(),
            )?;
            b.emit(entry, Op::Call(release, vec![input]), plain())?;
            b.emit(entry, Op::Call(release, vec![output]), plain())?;
            end(b, entry, Terminator::Return(vec![]))
        })
        .unwrap();
    f.verify().unwrap();

    let instructions = &mut f.body(id).blocks[0].instructions;
    let output = instructions[2].results[0];
    instructions[3].op = Op::Call(subview, vec![output]);
    assert_eq!(
        f.verify().unwrap_err().kind,
        StorageProblem::Aliasing(output)
    );
}

#[test]
fn matching_guard_edges_must_prove_both_bounds_at_join() {
    let mut f = Fixture::default();
    let id = f.declare(
        "guard",
        vec![BUFFER, Type::I64],
        vec![],
        vec![Param::Read, Param::Scalar],
        vec![],
        false,
    );
    f.module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let [buffer, index] = *b.params(entry)? else {
                unreachable!()
            };
            let zero = one(b, entry, Op::Const(Constant::I64(0)))?;
            let below_zero = one(b, entry, Op::Compare(Compare::Lt, index, zero))?;
            let upper = b.block(&[], plain())?;
            let load = b.block(&[], plain())?;
            let done = b.block(&[], plain())?;
            end(
                b,
                entry,
                Terminator::Branch(below_zero, Edge::new(done, []), Edge::new(upper, [])),
            )?;
            let len = one(b, upper, Op::Len(buffer))?;
            let in_range = one(b, upper, Op::Compare(Compare::Lt, index, len))?;
            end(
                b,
                upper,
                Terminator::Branch(in_range, Edge::new(load, []), Edge::new(done, [])),
            )?;
            b.emit(load, Op::Load(buffer, index), plain())?;
            end(b, load, Terminator::Jump(Edge::new(done, [])))?;
            end(b, done, Terminator::Return(vec![]))
        })
        .unwrap();
    f.verify().unwrap();

    let entry = &mut f.body(id).blocks[0];
    let [buffer, index] = entry.params[..] else {
        unreachable!()
    };
    let Terminator::Branch(_, negative, _) = &mut entry.exit.as_mut().unwrap().term else {
        unreachable!()
    };
    negative.target = BlockId(id, 2);
    assert_eq!(
        f.verify().unwrap_err().kind,
        StorageProblem::UnprovenBounds { buffer, index }
    );
}

/// Text read out of rows borrows from their owner, across the edge that
/// moves the owner and no further.
#[test]
fn text_in_rows_lives_exactly_as_long_as_the_rows() {
    let mut f = Fixture::default();
    let allocate = f.declare(
        "allocate",
        vec![],
        vec![Type::ROWS],
        vec![],
        vec![crate::native_ssa::rows::OWNED],
        false,
    );
    let release = f.declare(
        "release",
        vec![Type::ROWS],
        vec![],
        vec![Param::Release(Owner::Unique)],
        vec![],
        false,
    );
    let text = f.declare(
        "text",
        vec![Type::ROWS],
        vec![Type::TEXT],
        vec![Param::Read],
        vec![ResultMode::View(0)],
        false,
    );
    let read = f.declare(
        "read",
        vec![Type::TEXT],
        vec![],
        vec![Param::Read],
        vec![],
        false,
    );
    let write = f.declare(
        "write",
        vec![Type::ROWS, Type::TEXT],
        vec![],
        vec![Param::Write, Param::Read],
        vec![],
        false,
    );
    let id = f.declare("move", vec![], vec![], vec![], vec![], false);
    let mut view = None;
    f.module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let first = one(b, entry, Op::Call(allocate, vec![]))?;
            let second = one(b, entry, Op::Call(allocate, vec![]))?;
            let field = one(b, entry, Op::Call(text, vec![first]))?;
            view = Some(field);
            let next = b.block(&[Type::ROWS, Type::ROWS], plain())?;
            end(b, entry, Terminator::Jump(Edge::new(next, [second, first])))?;
            let [left, right] = *b.params(next)? else {
                unreachable!()
            };
            b.emit(next, Op::Call(release, vec![left]), plain())?;
            b.emit(next, Op::Call(read, vec![field]), plain())?;
            b.emit(next, Op::Call(release, vec![right]), plain())?;
            end(b, next, Terminator::Return(vec![]))
        })
        .unwrap();
    f.verify().unwrap();
    let view = view.unwrap();

    // The owner moved to the second parameter, so its release ends the view.
    f.body(id).blocks[1].instructions.swap(1, 2);
    assert_eq!(
        f.verify().unwrap_err().kind,
        StorageProblem::DeadBuffer(view)
    );
    f.body(id).blocks[1].instructions.swap(1, 2);
    // Swapping which owner moves where must move the view with it.
    let Terminator::Jump(edge) = &mut f.body(id).blocks[0].exit.as_mut().unwrap().term else {
        unreachable!()
    };
    edge.args.swap(0, 1);
    assert_eq!(
        f.verify().unwrap_err().kind,
        StorageProblem::DeadBuffer(view)
    );
    let Terminator::Jump(edge) = &mut f.body(id).blocks[0].exit.as_mut().unwrap().term else {
        unreachable!()
    };
    edge.args.swap(0, 1);
    f.verify().unwrap();

    // A write may move the arena, so the text cannot come from the same rows.
    let owner = f.body(id).blocks[1].params[1];
    let Op::Call(callee, args) = &mut f.body(id).blocks[1].instructions[1].op else {
        unreachable!()
    };
    (*callee, *args) = (write, vec![owner, view]);
    assert!(matches!(
        f.verify().unwrap_err().kind,
        StorageProblem::Aliasing(_)
    ));
}

#[test]
fn text_borrowed_from_rows_cannot_be_published() {
    let mut f = Fixture::default();
    let text = f.declare(
        "text",
        vec![Type::ROWS],
        vec![Type::TEXT],
        vec![Param::Read],
        vec![ResultMode::View(0)],
        false,
    );
    let id = f.declare(
        "publish",
        vec![Type::ROWS],
        vec![Type::TEXT],
        vec![Param::Read],
        vec![ResultMode::Allocate {
            owner: Owner::Unique,
            length: None,
        }],
        false,
    );
    f.module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let field = one(b, entry, Op::Call(text, vec![b.params(entry)?[0]]))?;
            end(b, entry, Terminator::Return(vec![field]))
        })
        .unwrap();
    assert!(matches!(
        f.verify().unwrap_err().kind,
        StorageProblem::EscapingView(_)
    ));
    // The converse view, rows inside text, has no meaning.
    let signature = &mut f.module.functions[text.0].signature;
    (signature.params, signature.results) = (vec![Type::TEXT], vec![Type::ROWS]);
    f.module.functions[id.0].body = None;
    assert!(matches!(
        f.verify().unwrap_err().kind,
        StorageProblem::InvalidContract(_)
    ));
}

/// A module that allocates `owner`, views it as `view`, moves it through a
/// block edge and reads the view there before or after the release.
fn moved_view(owner: Type, view: Type, owned: ResultMode, early: bool) -> Fixture {
    let mut f = Fixture::default();
    let allocate = f.declare("allocate", vec![], vec![owner], vec![], vec![owned], false);
    let release = vec![Param::Release(Owner::Unique)];
    let release = f.declare("release", vec![owner], vec![], release, vec![], false);
    let results = vec![ResultMode::View(0)];
    let borrow = f.declare(
        "view",
        vec![owner],
        vec![view],
        vec![Param::Read],
        results,
        false,
    );
    let read = f.declare("read", vec![view], vec![], vec![Param::Read], vec![], false);
    let id = f.declare("move", vec![], vec![], vec![], vec![], false);
    f.module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let value = one(b, entry, Op::Call(allocate, vec![]))?;
            let part = one(b, entry, Op::Call(borrow, vec![value]))?;
            let next = b.block(&[owner], plain())?;
            end(b, entry, Terminator::Jump(Edge::new(next, [value])))?;
            let mut last = [(release, b.params(next)?[0]), (read, part)];
            if !early {
                last.reverse();
            }
            for (callee, value) in last {
                b.emit(next, Op::Call(callee, vec![value]), plain())?;
            }
            end(b, next, Terminator::Return(vec![]))
        })
        .unwrap();
    f
}

/// Nobody frees constant bytes, so they cannot leave as an owner.
#[test]
fn constant_bytes_leave_only_as_a_constant() {
    for op in [Op::EmptyBytes, Op::Bytes([0, 255].into())] {
        for (mode, admitted) in [
            (ResultMode::Constant, true),
            (super::super::bytes::OWNED, false),
        ] {
            let mut f = Fixture::default();
            let id = f.declare(
                "entry",
                vec![],
                vec![Type::BYTES],
                vec![],
                vec![mode],
                false,
            );
            f.module.functions[id.0].signature.effects = [Effect::Host].into();
            let mut value = None;
            f.module
                .define(id, plain(), |b| {
                    let entry = b.entry();
                    let constant = one(b, entry, op.clone())?;
                    value = Some(constant);
                    end(b, entry, Terminator::Return(vec![constant]))
                })
                .unwrap();
            let refused = f.verify().map(|_| ()).map_err(|error| error.kind);
            let expected = if admitted {
                Ok(())
            } else {
                Err(StorageProblem::EscapingView(value.unwrap()))
            };
            assert_eq!(refused, expected, "{op:?}");
        }
    }
}

/// A constant may meet a view at a join. The result is then a view of that
/// owner, whichever edge comes first, and views of two owners have no result.
#[test]
fn a_constant_meets_a_view_and_lives_as_long_as_its_owner() {
    for (swapped, constant) in [
        (false, Op::EmptyText),
        (true, Op::EmptyText),
        (false, Op::Text("some".into())),
        (true, Op::Text("some".into())),
    ] {
        let mut f = Fixture::default();
        let owner = Owner::Unique;
        let allocate = f.declare(
            "allocate",
            vec![],
            vec![Type::ROWS],
            vec![],
            vec![ResultMode::Allocate {
                owner,
                length: None,
            }],
            false,
        );
        let text = f.declare(
            "text",
            vec![Type::ROWS],
            vec![Type::TEXT],
            vec![Param::Read],
            vec![ResultMode::View(0)],
            false,
        );
        let read = f.declare(
            "read",
            vec![Type::TEXT],
            vec![],
            vec![Param::Read],
            vec![],
            false,
        );
        let release = f.declare(
            "release",
            vec![Type::ROWS],
            vec![],
            vec![Param::Release(owner)],
            vec![],
            false,
        );
        let id = f.declare(
            "caller",
            vec![Type::BOOL],
            vec![],
            vec![Param::Scalar],
            vec![],
            false,
        );
        let mut values = None;
        f.module
            .define(id, plain(), |b| {
                let entry = b.entry();
                let condition = b.params(entry)?[0];
                let first = one(b, entry, Op::Call(allocate, vec![]))?;
                let second = one(b, entry, Op::Call(allocate, vec![]))?;
                let field = one(b, entry, Op::Call(text, vec![first]))?;
                let other = one(b, entry, Op::Call(text, vec![second]))?;
                let constant = one(b, entry, constant.clone())?;
                let next = b.block(&[Type::TEXT], plain())?;
                let lent = b.params(next)?[0];
                values = Some((lent, other));
                let mut edges = [Edge::new(next, [field]), Edge::new(next, [constant])];
                if swapped {
                    edges.swap(0, 1);
                }
                let [yes, no] = edges;
                end(b, entry, Terminator::Branch(condition, yes, no))?;
                b.emit(next, Op::Call(release, vec![second]), plain())?;
                b.emit(next, Op::Call(read, vec![lent]), plain())?;
                b.emit(next, Op::Call(release, vec![first]), plain())?;
                end(b, next, Terminator::Return(vec![]))
            })
            .unwrap();
        f.verify().unwrap();
        let (lent, other) = values.unwrap();
        let dead = StorageProblem::DeadBuffer(lent);

        // Its owner ends first.
        f.body(id).blocks[1].instructions.swap(1, 2);
        assert_eq!(f.verify().unwrap_err().kind, dead);
        f.body(id).blocks[1].instructions.swap(1, 2);
        // The other path views another owner, which is live or not.
        for released in [false, true] {
            let Terminator::Branch(_, yes, no) =
                &mut f.body(id).blocks[0].exit.as_mut().unwrap().term
            else {
                unreachable!()
            };
            let edge = if swapped { yes } else { no };
            edge.args[0] = other;
            if released {
                f.body(id).blocks[1].instructions.swap(0, 1);
            }
            assert_eq!(f.verify().unwrap_err().kind, dead);
        }
    }
}

#[test]
fn text_and_bytes_view_each_other_until_their_owner_ends() {
    let (text, bytes) = (
        crate::native_ssa::text::OWNED_TEXT,
        crate::native_ssa::bytes::OWNED,
    );
    for (owner, view, owned) in [
        (Type::TEXT, Type::BYTES, text),
        (Type::BYTES, Type::TEXT, bytes),
        (Type::BYTES, Type::BYTES, bytes),
    ] {
        moved_view(owner, view, owned, false).verify().unwrap();
        assert!(matches!(
            moved_view(owner, view, owned, true)
                .verify()
                .unwrap_err()
                .kind,
            StorageProblem::DeadBuffer(_)
        ));
    }
    // Words are neither.
    for (owner, view, owned) in [
        (BUFFER, Type::BYTES, crate::native_ssa::sequence::OWNED),
        (Type::BYTES, Type::ROWS, bytes),
    ] {
        assert!(matches!(
            moved_view(owner, view, owned, false)
                .verify()
                .unwrap_err()
                .kind,
            StorageProblem::InvalidContract(_)
        ));
    }
}

#[test]
fn an_older_owner_dominates_a_loop_that_leaves_it_alone() {
    // What the loop body does with the older owner, and with one of its own.
    for (releases, acquires, expected) in [
        (false, false, true),
        (true, false, false),
        (false, true, false),
    ] {
        let mut f = Fixture::default();
        let alloc = f.alloc(Owner::Unique);
        let release = f.release(Owner::Unique);
        let id = f.declare(
            "loop",
            vec![Type::BOOL],
            vec![],
            vec![Param::Scalar],
            vec![],
            false,
        );
        f.module
            .define(id, plain(), |b| {
                let entry = b.entry();
                let cond = b.params(entry)?[0];
                let len = one(b, entry, Op::Const(Constant::I64(2)))?;
                let owner = one(b, entry, Op::Call(alloc, vec![len]))?;
                let [header, body, done] = [
                    b.block(&[], plain())?,
                    b.block(&[], plain())?,
                    b.block(&[], plain())?,
                ];
                end(b, entry, Terminator::Jump(Edge::new(header, [])))?;
                one(b, header, Op::Len(owner))?;
                end(
                    b,
                    header,
                    Terminator::Branch(cond, Edge::new(body, []), Edge::new(done, [])),
                )?;
                if releases {
                    b.emit(body, Op::Call(release, vec![owner]), plain())?;
                }
                if acquires {
                    one(b, body, Op::Call(alloc, vec![len]))?;
                }
                end(b, body, Terminator::Jump(Edge::new(header, [])))?;
                b.emit(done, Op::Call(release, vec![owner]), plain())?;
                end(b, done, Terminator::Return(vec![]))
            })
            .unwrap();
        match f.verify() {
            Ok(_) => assert!(expected),
            Err(error) => {
                assert!(!expected, "{error:?}");
                assert!(
                    matches!(error.kind, StorageProblem::JoinOwners(_)),
                    "{error:?}"
                );
            }
        }
    }
}

/// Arms of different lengths that disagree about a value change the state at
/// every join. A walk that reaches a join by its short arm first would repeat
/// everything after it, for each join before it.
#[test]
fn a_walk_visits_each_block_once_without_loops() {
    let mut f = Fixture::default();
    let id = f.declare(
        "joins",
        vec![Type::BOOL],
        vec![],
        vec![Param::Scalar],
        vec![],
        false,
    );
    f.module
        .define(id, plain(), |b| {
            let mut block = b.entry();
            let condition = b.params(block)?[0];
            for _ in 0..30 {
                let empty = one(b, block, Op::EmptyText)?;
                let text = one(b, block, Op::Text("a".into()))?;
                let long = b.block(&[], plain())?;
                let join = b.block(&[Type::TEXT], plain())?;
                let [short, other] = [Edge::new(join, [empty]), Edge::new(long, [])];
                end(b, block, Terminator::Branch(condition, short, other))?;
                end(b, long, Terminator::Jump(Edge::new(join, [text])))?;
                block = join;
            }
            end(b, block, Terminator::Return(vec![]))
        })
        .unwrap();
    let before = flow::VISITS.get();
    f.verify().unwrap();
    let blocks = f.body(id).blocks.len();
    assert_eq!(flow::VISITS.get() - before, blocks);
}

/// A shared body takes and returns memory only. The lowering labels a lane of
/// any other owner by its type in the source.
#[test]
fn a_file_or_task_cannot_cross_the_call_of_a_shared_body() {
    let mut f = Fixture::default();
    let id = f.declare(
        "shared body",
        vec![Type::I64, BUFFER],
        vec![Type::I64],
        vec![Param::Scalar, Param::Take(Owner::Unique)],
        vec![ResultMode::Scalar],
        false,
    );
    let release = f.release(Owner::Unique);
    f.module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let params = b.params(entry)?.to_vec();
            b.emit(entry, Op::Call(release, vec![params[1]]), plain())?;
            end(b, entry, Terminator::Return(vec![params[0]]))
        })
        .unwrap();
    f.verify().unwrap();
    let refused =
        |f: &Fixture| f.verify().unwrap_err().kind == StorageProblem::InvalidContract(RESOURCE);
    // A number, or a collection that holds one.
    for lane in 0..2 {
        let known = std::mem::replace(
            &mut f.contracts.get_mut(&id).unwrap().params[lane],
            Param::Resource,
        );
        assert!(refused(&f), "argument {lane}");
        f.contracts.get_mut(&id).unwrap().params[lane] = known;
    }
    f.contracts.get_mut(&id).unwrap().results[0] = ResultMode::Resource;
    assert!(refused(&f));
}

/// A shared body can return a view of an argument that it borrows, or a
/// constant, and has to show that it is one.
#[test]
fn a_body_shows_which_argument_its_result_views() {
    let build = |returned: usize, mode: ResultMode, first: Param| {
        let mut f = Fixture::default();
        let id = f.declare(
            "shared body",
            vec![Type::TEXT; 2],
            vec![Type::TEXT],
            vec![first, Param::Read],
            vec![mode],
            false,
        );
        f.module
            .define(id, plain(), |b| {
                let entry = b.entry();
                let empty = one(b, entry, Op::EmptyText)?;
                let params = b.params(entry)?.to_vec();
                let value = params.get(returned).copied().unwrap_or(empty);
                end(b, entry, Terminator::Return(vec![value]))
            })
            .unwrap();
        f.verify().map(drop).map_err(|error| error.kind)
    };
    let view = ResultMode::View;
    let escapes = |result| matches!(result, Err(StorageProblem::EscapingView(_)));
    let invalid = |result| matches!(result, Err(StorageProblem::InvalidContract(_)));
    assert_eq!(build(0, view(0), Param::Read), Ok(()));
    assert!(escapes(build(0, view(1), Param::Read)));
    // A constant lives as long as any argument, but a view is no constant.
    assert_eq!(build(2, view(0), Param::Read), Ok(()));
    assert_eq!(build(2, ResultMode::Constant, Param::Read), Ok(()));
    assert!(escapes(build(0, ResultMode::Constant, Param::Read)));
    // What the body takes ends with it.
    assert!(invalid(build(0, view(0), Param::Take(Owner::Unique))));
    assert!(invalid(build(0, view(5), Param::Read)));

    // Nothing shows it for an external helper.
    let mut f = Fixture::default();
    let results = vec![ResultMode::Constant];
    f.declare("helper", vec![], vec![Type::TEXT], vec![], results, false);
    let refused = f.verify().map(drop).map_err(|error| error.kind);
    assert!(invalid(refused));
}

/// The caller of a shared body, with every block that a test can change:
///
/// ```text
/// entry(p: Read)  x, y ← owners; w ← view of x; call body(x, y)
/// done(r, v)      r is new and v views y: read both, then release r and y
/// clean()         the call failed: release y
/// ```
struct Caller {
    f: Fixture,
    body: FunctionId,
    id: FunctionId,
    release: FunctionId,
    /// `[p, x, y, w, r, v]`
    values: [ValueId; 6],
}

impl Caller {
    fn new() -> Self {
        let mut f = Fixture::default();
        let owned = ResultMode::Allocate {
            owner: Owner::Unique,
            length: None,
        };
        let alloc = f.alloc(Owner::Unique);
        let release = f.release(Owner::Unique);
        let view = f.view();
        // It uses up the first argument and returns a view of the second.
        let body = f.declare(
            "shared body",
            vec![BUFFER; 2],
            vec![BUFFER; 2],
            vec![Param::Take(Owner::Unique), Param::Read],
            vec![owned, ResultMode::View(1)],
            true,
        );
        f.module
            .define(body, plain(), |b| {
                let entry = b.entry();
                end(b, entry, Terminator::Return(b.params(entry)?.to_vec()))
            })
            .unwrap();
        let id = f.declare(
            "caller",
            vec![BUFFER],
            vec![],
            vec![Param::Read],
            vec![],
            true,
        );
        let mut values = None;
        f.module
            .define(id, plain(), |b| {
                let entry = b.entry();
                let p = b.params(entry)?[0];
                let two = one(b, entry, Op::Const(Constant::I64(2)))?;
                let [x, y] = [
                    one(b, entry, Op::Call(alloc, vec![two]))?,
                    one(b, entry, Op::Call(alloc, vec![two]))?,
                ];
                let w = one(b, entry, Op::Call(view, vec![x]))?;
                let done = b.block(&[BUFFER; 2], plain())?;
                let clean = b.block(&[], plain())?;
                let term = Terminator::TryCall {
                    callee: body,
                    args: vec![x, y],
                    success: done,
                    cleanup: Some(Edge::new(clean, [])),
                    sites: None,
                };
                end(b, entry, term)?;
                let [r, v] = *b.params(done)? else {
                    unreachable!()
                };
                one(b, done, Op::Len(r))?;
                one(b, done, Op::Len(v))?;
                for owner in [r, y] {
                    b.emit(done, Op::Call(release, vec![owner]), plain())?;
                }
                end(b, done, Terminator::Return(vec![]))?;
                b.emit(clean, Op::Call(release, vec![y]), plain())?;
                end(b, clean, Terminator::Resume)?;
                values = Some([p, x, y, w, r, v]);
                Ok(())
            })
            .unwrap();
        Self {
            f,
            body,
            id,
            release,
            values: values.unwrap(),
        }
    }

    fn block(&mut self, at: usize) -> &mut Block {
        &mut self.f.body(self.id).blocks[at]
    }

    fn pass(&mut self, args: [ValueId; 2]) {
        let Terminator::TryCall { args: old, .. } = &mut self.block(0).exit.as_mut().unwrap().term
        else {
            unreachable!()
        };
        *old = args.into();
    }

    /// Release a value before the other steps of a block.
    fn end_early(&mut self, block: usize, value: ValueId) {
        let step = Instruction {
            op: Op::Call(self.release, vec![value]),
            results: vec![],
            metadata: plain(),
        };
        let steps = &mut self.block(block).instructions;
        let at = if block == 0 { steps.len() } else { 0 };
        steps.insert(at, step);
    }

    fn contract(&mut self) -> &mut Contract {
        self.f.contracts.get_mut(&self.body).unwrap()
    }
}

/// Each edit makes one mistake around the call of a shared body. The verifier
/// has to name it, since the lowering could make any of them.
#[test]
fn every_rule_for_the_call_of_a_shared_body_is_enforced() {
    use StorageProblem::{
        Aliasing, DeadBuffer, DuplicateTransfer, EscapingView, InvalidContract, LeakedOwner,
        MissingContract, NotOwner, WrongOwner,
    };
    Caller::new().f.verify().unwrap();
    type Edit = fn(&mut Caller, [ValueId; 6]);
    let expect = |what: &str, edit: Edit, kind: fn([ValueId; 6]) -> StorageProblem| {
        let mut caller = Caller::new();
        let values = caller.values;
        edit(&mut caller, values);
        let found = caller.f.verify().map(drop).map_err(|error| error.kind);
        assert_eq!(found, Err(kind(values)), "{what}");
    };

    // Arguments.
    expect(
        "the taken value is passed twice",
        |c, [_, x, ..]| c.pass([x, x]),
        |[_, x, ..]| Aliasing(x),
    );
    expect(
        "a value is taken twice",
        |c, [_, x, ..]| {
            let owned = c.contract().results[0];
            *c.contract() = Contract {
                params: vec![Param::Take(Owner::Unique); 2],
                results: vec![owned; 2],
            };
            c.pass([x, x]);
        },
        |[_, x, ..]| DuplicateTransfer(x),
    );
    expect(
        "a view of the taken value is passed too",
        |c, [_, x, _, w, ..]| c.pass([x, w]),
        |[_, _, _, w, ..]| Aliasing(w),
    );
    expect(
        "a view is taken",
        |c, [_, _, y, w, ..]| c.pass([w, y]),
        |[_, _, _, w, ..]| NotOwner(w),
    );
    expect(
        "a borrowed argument of the caller is taken",
        |c, [p, _, y, ..]| c.pass([p, y]),
        |[p, ..]| NotOwner(p),
    );
    expect(
        "an owner of another class is taken",
        |c, _| {
            c.contract().params[0] = Param::Take(Owner::Shared);
            let shared = ResultMode::Allocate {
                owner: Owner::Shared,
                length: None,
            };
            c.contract().results[0] = shared;
        },
        |[_, x, ..]| WrongOwner(x),
    );

    // State before the call.
    expect(
        "the taken value has ended",
        |c, [_, x, ..]| c.end_early(0, x),
        |[_, x, ..]| DeadBuffer(x),
    );
    expect(
        "the value that is only read has ended",
        |c, [_, _, y, ..]| c.end_early(0, y),
        |[_, _, y, ..]| DeadBuffer(y),
    );

    // State after it.
    expect(
        "the taken value is read later",
        |c, [_, x, ..]| c.block(1).instructions[0].op = Op::Len(x),
        |[_, x, ..]| DeadBuffer(x),
    );
    expect(
        "a view of the taken value is read later",
        |c, [_, _, _, w, ..]| c.block(1).instructions[0].op = Op::Len(w),
        |[_, _, _, w, ..]| DeadBuffer(w),
    );
    expect(
        "the taken value is released again",
        |c, [_, x, ..]| c.end_early(1, x),
        |[_, x, ..]| DeadBuffer(x),
    );

    // Results.
    expect(
        "a new result is lost",
        |c, _| drop(c.block(1).instructions.remove(2)),
        |[_, _, _, _, r, _]| LeakedOwner(r),
    );
    expect(
        "a returned view is released",
        |c, [.., v]| c.end_early(1, v),
        |[.., v]| NotOwner(v),
    );
    expect(
        "a returned view outlives its owner",
        |c, [_, _, y, ..]| {
            c.block(1).instructions.pop();
            c.end_early(1, y);
        },
        |[.., v]| DeadBuffer(v),
    );

    // The failure edge.
    expect(
        "a failed call loses what the caller owns",
        |c, _| c.block(2).instructions.clear(),
        |[_, _, y, ..]| LeakedOwner(y),
    );
    expect(
        "a failed call releases what the body took",
        |c, [_, x, ..]| c.end_early(2, x),
        |[_, x, ..]| DeadBuffer(x),
    );

    // The body and its contract.
    expect(
        "the contract is missing",
        |c, _| {
            let body = c.body;
            c.f.contracts.remove(&body);
        },
        |_| MissingContract(FunctionId(3)),
    );
    let body = Caller::new().body;
    let [a, b] = [0, 1].map(|at| ValueId(body, at));
    let returns = |values: [ValueId; 2]| {
        let mut caller = Caller::new();
        let block = &mut caller.f.body(body).blocks[0];
        block.exit.as_mut().unwrap().term = Terminator::Return(values.into());
        caller.f.verify().map(drop).map_err(|error| error.kind)
    };
    assert_eq!(returns([a, b]), Ok(()));
    // A view as a new value, and views of the wrong argument.
    assert_eq!(returns([b, b]), Err(EscapingView(b)));
    assert_eq!(returns([a, a]), Err(EscapingView(a)));
    // The view is right, but it is also returned as new, and the taken value
    // is lost.
    let mut caller = Caller::new();
    caller.contract().results[0] = ResultMode::View(1);
    let block = &mut caller.f.body(body).blocks[0];
    block.exit.as_mut().unwrap().term = Terminator::Return(vec![b, b]);
    let lost = caller.f.verify().unwrap_err().kind;
    assert_eq!(lost, LeakedOwner(a));
    // One mode for each argument and result.
    for lane in ["argument", "result"] {
        let mut caller = Caller::new();
        match lane {
            "argument" => drop(caller.contract().params.pop()),
            _ => drop(caller.contract().results.pop()),
        }
        let kind = caller.f.verify().unwrap_err().kind;
        assert!(matches!(kind, InvalidContract(_)), "{lane}: {kind:?}");
    }
}
