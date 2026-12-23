use super::*;
use crate::native_ssa::{
    builder::Builder,
    llvm::{
        self,
        toolchain::{Helper, Optimization},
    },
    tests::{end, one, plain},
};
use std::{fs, path::Path, process::Command};

const BUFFER: Type = Type::Buffer(Scalar::I64);

fn fixture() -> (Module, Contracts, [FunctionId; 2], ScopeEnds) {
    let mut module = Module::default();
    let mut contracts = Contracts::new();
    let mut declare =
        |name: &str, params: &[(Type, Param)], results: &[(Type, ResultMode)], can_fail| {
            let id = module
                .declare(
                    name,
                    Signature {
                        params: params.iter().map(|p| p.0).collect(),
                        results: results.iter().map(|r| r.0).collect(),
                        effects: [Effect::Host, Effect::ReadMemory, Effect::WriteMemory].into(),
                        can_fail,
                    },
                )
                .unwrap();
            contracts.insert(
                id,
                Contract {
                    params: params.iter().map(|p| p.1).collect(),
                    results: results.iter().map(|r| r.1).collect(),
                },
            );
            id
        };
    let invalid = [(Type::BOOL, ResultMode::Scalar)];
    let root = declare("kernel", &[], &[(Type::I64, ResultMode::Scalar)], true);
    let worker_args = [(BUFFER, Param::Read), (BUFFER, Param::Write)];
    let worker = declare("worker", &worker_args, &invalid, false);
    let attempt_outer = declare("try_outer_v1", &[], &invalid, false);
    let attempt_inner = declare("try_inner_v1", &[], &invalid, false);
    let take_outer = declare(
        "take_outer_v1",
        &[],
        &[(
            BUFFER,
            ResultMode::Allocate {
                owner: Owner::Unique,
                length: Some(1),
            },
        )],
        false,
    );
    let take_inner = declare(
        "take_inner_v1",
        &[],
        &[(
            BUFFER,
            ResultMode::Allocate {
                owner: Owner::Scratch,
                length: Some(1),
            },
        )],
        false,
    );
    let release_outer = declare(
        "release_outer_v1",
        &[(BUFFER, Param::Release(Owner::Unique))],
        &[],
        false,
    );
    let release_inner = declare(
        "release_inner_v1",
        &[(BUFFER, Param::Release(Owner::Scratch))],
        &[],
        false,
    );
    let step = declare("step_v1", &worker_args, &invalid, false);
    let body = declare("kernel_body", &[], &[(Type::I64, ResultMode::Scalar)], true);
    let [outer_site, inner_site, step_site] =
        ["outer reserve", "scratch reserve", "step"].map(|operation| {
            module
                .add_failure_site(FailureSite {
                    class: crate::FailureClass::HostAbort,
                    operation: operation.into(),
                    message: None,
                    origin: None,
                })
                .unwrap()
        });
    module
        .define(worker, plain(), |b| {
            let entry = b.entry();
            let failed = one(b, entry, Op::Call(step, b.params(entry)?.to_vec()))?;
            end(b, entry, Terminator::Return(vec![failed]))
        })
        .unwrap();
    let mut ends = ScopeEnds::new();
    module
        .define(root, plain(), |b| {
            let success = b.block(&[Type::I64], plain())?;
            end(
                b,
                b.entry(),
                Terminator::TryCall {
                    callee: body,
                    args: vec![],
                    success,
                    cleanup: None,
                    sites: None,
                },
            )?;
            end(b, success, Terminator::Return(b.params(success)?.to_vec()))
        })
        .unwrap();
    module
        .define(body, plain(), |b| {
            let entry = b.entry();
            let zero = one(b, entry, Op::Const(Constant::I64(0)))?;
            let one_value = one(b, entry, Op::Const(Constant::I64(1)))?;
            let iterations = one(b, entry, Op::Const(Constant::I64(2)))?;
            let failed = one(b, entry, Op::Call(attempt_outer, vec![]))?;
            let fail_outer = b.block(&[], plain())?;
            let start = b.block(&[], plain())?;
            let header = b.block(&[BUFFER, Type::I64], plain())?;
            let check_inner = b.block(&[], plain())?;
            let work = b.block(&[], plain())?;
            let fail_inner = b.block(&[], plain())?;
            let fail_step = b.block(&[], plain())?;
            let next = b.block(&[], plain())?;
            let finish = b.block(&[], plain())?;
            end(
                b,
                entry,
                Terminator::Branch(failed, Edge::new(fail_outer, []), Edge::new(start, [])),
            )?;
            end(
                b,
                fail_outer,
                Terminator::Fail {
                    site: outer_site,
                    lane: None,
                },
            )?;
            let outer = one(b, start, Op::Call(take_outer, vec![]))?;
            end(b, start, Terminator::Jump(Edge::new(header, [outer, zero])))?;
            let [outer, lane] = *b.params(header)? else {
                unreachable!()
            };
            let more = one(b, header, Op::Compare(Compare::Lt, lane, iterations))?;
            end(
                b,
                header,
                Terminator::Branch(more, Edge::new(check_inner, []), Edge::new(finish, [])),
            )?;
            let failed = one(b, check_inner, Op::Call(attempt_inner, vec![]))?;
            end(
                b,
                check_inner,
                Terminator::Branch(failed, Edge::new(fail_inner, []), Edge::new(work, [])),
            )?;
            end(
                b,
                fail_inner,
                Terminator::Fail {
                    site: inner_site,
                    lane: Some(lane),
                },
            )?;
            let inner = one(b, work, Op::Call(take_inner, vec![]))?;
            let failed = one(b, work, Op::Call(worker, vec![outer, inner]))?;
            end(
                b,
                work,
                Terminator::Branch(failed, Edge::new(fail_step, []), Edge::new(next, [])),
            )?;
            end(
                b,
                fail_step,
                Terminator::Fail {
                    site: step_site,
                    lane: Some(lane),
                },
            )?;
            let next_lane = one(b, next, Op::WrapAdd(lane, one_value))?;
            ends.insert(next, vec![inner]);
            end(
                b,
                next,
                Terminator::Jump(Edge::new(header, [outer, next_lane])),
            )?;
            let out = one(b, finish, Op::Load(outer, zero))?;
            end(b, finish, Terminator::Return(vec![out]))
        })
        .unwrap();
    (module, contracts, [release_outer, release_inner], ends)
}

#[test]
fn missing_loop_scope_or_release_is_rejected() {
    let (module, contracts, releases, ends) = fixture();
    let verified = module.verify().unwrap();
    assert!(matches!(
        insert(verified, &contracts, &releases, &ScopeEnds::new()),
        Err(LowerError::Storage(StorageError {
            kind: StorageProblem::ScratchBackedge(_),
            ..
        }))
    ));
    assert!(matches!(
        insert(verified, &contracts, &releases[..1], &ends),
        Err(LowerError::Storage(StorageError {
            kind: StorageProblem::MissingRelease(_),
            ..
        }))
    ));
    let lowered = insert(verified, &contracts, &releases, &ends).unwrap();
    assert_eq!(
        lowered,
        insert(
            lowered.verify().unwrap(),
            &contracts,
            &releases,
            &ScopeEnds::new()
        )
        .unwrap()
    );
}

#[test]
fn generated_normal_and_failed_exits_release_real_scratch() {
    let (module, contracts, releases, ends) = fixture();
    let lowered = insert(module.verify().unwrap(), &contracts, &releases, &ends).unwrap();
    let verified = lowered
        .verify()
        .unwrap()
        .verify_storage(&contracts)
        .unwrap();
    let admitted: Vec<_> = lowered
        .functions
        .iter()
        .filter(|f| f.body.is_none())
        .map(|f| (f.name.as_str(), &f.signature))
        .collect();
    let ir = llvm::emit(verified.ssa(), &admitted).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("cleanup.ll");
    let object = dir.path().join("cleanup.o");
    let binary = dir.path().join("cleanup-test");
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/native_cpu_cleanup/main.rs");
    fs::write(&source, ir).unwrap();
    let run_fixture = |backend: &str| {
        let linked = Command::new("rustc")
            .args([
                "--edition=2024",
                "--cfg",
                "test",
                "-C",
                "panic=abort",
                "-D",
                "warnings",
            ])
            .arg(&fixture)
            .arg("-C")
            .arg(format!("link-arg={}", object.display()))
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(
            linked.status.success(),
            "{backend}: {}",
            String::from_utf8_lossy(&linked.stderr)
        );
        let run = Command::new(&binary).output().unwrap();
        assert!(
            run.status.success(),
            "{backend}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
    };
    #[cfg(feature = "native-cranelift")]
    {
        let bytes = crate::native_ssa::clif::emit(verified.ssa(), &admitted).unwrap();
        fs::write(&object, bytes).unwrap();
        run_fixture("Cranelift");
    }
    let Some(helper) = Helper::for_tests() else {
        return;
    };
    for level in [Optimization::O0, Optimization::O3] {
        helper.compile_object(&source, &object, level).unwrap();
        run_fixture(&format!("LLVM {level:?}"));
    }
}

/// Acquire an owner and maybe fail, acquire a second and maybe fail, maybe
/// fail again with the same two, and return.
fn three_failures() -> (Module, Contracts, FunctionId, [FunctionId; 2], ScopeEnds) {
    let (mut module, mut contracts, releases, ends) = fixture();
    let take = module
        .functions
        .iter()
        .position(|f| f.name == "take_outer_v1");
    let take = FunctionId(take.unwrap());
    let site = module
        .add_failure_site(FailureSite {
            class: crate::FailureClass::Bounds,
            operation: "test".into(),
            message: Some("test".into()),
            origin: None,
        })
        .unwrap();
    let id = module
        .declare(
            "shared",
            Signature {
                params: vec![Type::BOOL],
                results: vec![],
                effects: [Effect::Host, Effect::ReadMemory, Effect::WriteMemory].into(),
                can_fail: true,
            },
        )
        .unwrap();
    contracts.insert(
        id,
        Contract {
            params: vec![Param::Scalar],
            results: vec![],
        },
    );
    module
        .define(id, plain(), |b| {
            let mut at = b.entry();
            let bad = b.params(at)?[0];
            for owned in [true, true, false] {
                if owned {
                    b.emit(at, Op::Call(take, vec![]), plain())?;
                }
                let [fail, next] = [b.block(&[], plain())?, b.block(&[], plain())?];
                end(
                    b,
                    at,
                    Terminator::Branch(bad, Edge::new(fail, []), Edge::new(next, [])),
                )?;
                end(b, fail, Terminator::Fail { site, lane: None })?;
                at = next;
            }
            end(b, at, Terminator::Return(vec![]))
        })
        .unwrap();
    (module, contracts, id, releases, ends)
}

#[test]
fn failures_share_the_cleanup_of_their_common_owners() {
    let (module, contracts, id, releases, ends) = three_failures();
    let lowered = insert(module.verify().unwrap(), &contracts, &releases, &ends).unwrap();
    let blocks = &lowered.functions[id.0].body.as_ref().unwrap().blocks;
    let calls = blocks.iter().flat_map(|block| &block.instructions);
    let calls = calls.filter(|i| matches!(i.op, Op::Call(callee, _) if callee == releases[0]));
    // Two at the normal exit and two shared, where separate ones need five.
    assert_eq!(calls.count(), 4);
}

/// A module with shared cleanup, broken by hand in one way at a time.
struct Broken {
    module: Module,
    contracts: Contracts,
    id: FunctionId,
}

impl Broken {
    fn change(&self, change: impl FnOnce(&mut Module, FunctionId)) -> Module {
        let mut module = self.module.clone();
        change(&mut module, self.id);
        module
    }

    /// The structural verifier's verdict.
    fn structure(&self, change: impl FnOnce(&mut Vec<Block>)) -> Problem {
        let module = self.change(|module, id| change(blocks(module, id)));
        module.verify().unwrap_err().kind
    }

    /// The ownership verifier's verdict on a module of valid structure.
    fn storage(&self, change: impl FnOnce(&mut Vec<Block>)) -> StorageProblem {
        let module = self.change(|module, id| change(blocks(module, id)));
        let verified = module.verify().unwrap();
        verified.verify_storage(&self.contracts).unwrap_err().kind
    }
}

fn blocks(module: &mut Module, id: FunctionId) -> &mut Vec<Block> {
    &mut module.functions[id.0].body.as_mut().unwrap().blocks
}

fn term(block: &mut Block) -> &mut Terminator {
    &mut block.exit.as_mut().unwrap().term
}

#[test]
fn every_rule_for_shared_cleanup_is_enforced() {
    let (module, contracts, id, releases, ends) = three_failures();
    let module = insert(module.verify().unwrap(), &contracts, &releases, &ends).unwrap();
    let body = module.functions[id.0].body.as_ref().unwrap();
    let find = |wanted: &dyn Fn(&Terminator) -> bool| -> Vec<usize> {
        let found = |block: &Block| wanted(&block.exit.as_ref().unwrap().term);
        let all = body.blocks.iter().enumerate();
        all.filter(|(_, block)| found(block))
            .map(|(at, _)| at)
            .collect()
    };
    let failures = find(&|term| matches!(term, Terminator::Unwind { .. }));
    let entry = |at: usize| match &body.blocks[at].exit.as_ref().unwrap().term {
        Terminator::Unwind { cleanup, .. } => cleanup.target,
        _ => unreachable!(),
    };
    let [early, late, again] = failures[..] else {
        panic!("{failures:?}")
    };
    // `two` releases the second owner and goes to `one`, which releases the
    // first and goes to `resume`.
    let (one, two) = (entry(early), entry(late));
    assert_eq!(entry(again), two);
    let [resume] = find(&|term| matches!(term, Terminator::Resume))[..] else {
        panic!()
    };
    let [normal] = find(&|term| matches!(term, Terminator::Return(_)))[..] else {
        panic!()
    };
    let to = |target: BlockId| Terminator::Jump(Edge::new(target, []));
    let enter =
        |blocks: &mut Vec<Block>, from: usize, target: BlockId| match term(&mut blocks[from]) {
            Terminator::Unwind { cleanup, .. } => cleanup.target = target,
            _ => unreachable!(),
        };
    let broken = Broken {
        module: module.clone(),
        contracts,
        id,
    };
    let bad = body.blocks[0].params[0];
    let invalid = Problem::InvalidCleanup;

    // Structure. Only a failure, or another cleanup block, enters cleanup.
    assert_eq!(
        broken.structure(|b| *term(&mut b[normal]) = to(one)),
        invalid
    );
    // Only cleanup resumes, so a record always precedes it.
    assert_eq!(
        broken.structure(|b| *term(&mut b[normal]) = Terminator::Resume),
        invalid
    );
    // Cleanup neither returns, starts another failure, nor branches.
    let edge = || Edge::new(BlockId(id, resume), []);
    for exit in [
        Terminator::Return(vec![]),
        Terminator::Fail {
            site: SiteId(0),
            lane: None,
        },
        Terminator::Unwind {
            site: SiteId(0),
            lanes: vec![],
            cleanup: edge(),
        },
        Terminator::Branch(bad, edge(), edge()),
    ] {
        let kind = broken.structure(|b| {
            *term(&mut b[one.1]) = exit;
            enter(b, again, BlockId(id, resume));
        });
        assert_eq!(kind, invalid);
    }
    // It ends: no block leads back to an earlier one or to itself.
    for target in [one, two] {
        let kind = broken.structure(|b| {
            *term(&mut b[one.1]) = to(target);
            // Keep `resume` reachable.
            enter(b, again, BlockId(id, resume));
        });
        assert_eq!(kind, invalid);
    }
    // It takes no parameters, and does nothing but call helpers for effect.
    let passes = broken.change(|module, id| {
        let body = module.functions[id.0].body.as_mut().unwrap();
        let value = ValueId(id, body.value_types.len());
        body.value_types.push(Type::BOOL);
        body.blocks[one.1].params.push(value);
        for block in &mut body.blocks {
            if let Terminator::Unwind { cleanup: edge, .. } | Terminator::Jump(edge) = term(block)
                && edge.target == one
            {
                edge.args.push(bad);
            }
        }
    });
    assert_eq!(passes.verify().unwrap_err().kind, invalid);
    let take = module
        .functions
        .iter()
        .position(|f| f.name == "take_outer_v1");
    let take = FunctionId(take.unwrap());
    let results = &module.functions[take.0].signature.results;
    for (op, types) in [
        (Op::Const(Constant::I64(0)), &vec![Type::I64]),
        (Op::Call(take, vec![]), results),
    ] {
        let computes = broken.change(|module, id| {
            let body = module.functions[id.0].body.as_mut().unwrap();
            let first = body.value_types.len();
            body.value_types.extend(types);
            let results = (first..body.value_types.len()).map(|at| ValueId(id, at));
            body.blocks[one.1].instructions.push(Instruction {
                op,
                results: results.collect(),
                metadata: plain(),
            });
        });
        assert_eq!(computes.verify().unwrap_err().kind, invalid);
    }

    // The failure itself: known site, at most two lanes, all of them Int.
    let lanes = |blocks: &mut Vec<Block>, new: Vec<ValueId>| match term(&mut blocks[early]) {
        Terminator::Unwind { lanes, .. } => *lanes = new,
        _ => unreachable!(),
    };
    assert!(matches!(
        broken.structure(|b| lanes(b, vec![bad; 3])),
        Problem::FailureLanes(_)
    ));
    assert!(matches!(
        broken.structure(|b| lanes(b, vec![bad])),
        Problem::Type { .. }
    ));

    let kind = broken.structure(|b| match term(&mut b[early]) {
        Terminator::Unwind { site, .. } => *site = SiteId(99),
        _ => unreachable!(),
    });
    assert_eq!(kind, Problem::MissingSite(SiteId(99)));
    let infallible = broken.change(|module, id| module.functions[id.0].signature.can_fail = false);
    assert_eq!(
        infallible.verify().unwrap_err().kind,
        Problem::UndeclaredFailure
    );

    // Dominance. A failure cannot release what it has not acquired.
    assert!(matches!(
        broken.structure(|b| enter(b, early, two)),
        Problem::DoesNotDominate(_)
    ));

    // Ownership. All ways into a block agree on what is live.
    let kind = broken.storage(|b| enter(b, again, one));
    assert!(matches!(kind, StorageProblem::JoinOwners(_)), "{kind:?}");
    // Nothing is left at the end, and nothing is released twice.
    let kind = broken.storage(|b| b[one.1].instructions.clear());
    assert!(matches!(kind, StorageProblem::LeakedOwner(_)), "{kind:?}");
    let kind = broken.storage(|b| {
        let release = b[two.1].instructions[0].clone();
        b[two.1].instructions.push(release);
    });
    assert!(matches!(kind, StorageProblem::DeadBuffer(_)), "{kind:?}");
}

/// `caller(code)` acquires owners 1 to 4. It lends 1 to a call that takes 3,
/// then lends 2 to a call that takes 4. A call returns what it took, or fails
/// after releasing it. Code 1 or 2 fails that call, and 3 fails the caller. The
/// caller only releases what it gets back, or also reads it.
fn failing_calls(reads: bool) -> (Module, Contracts, FunctionId, [FunctionId; 1]) {
    let mut module = Module::default();
    let mut contracts = Contracts::new();
    let owned = ResultMode::Allocate {
        owner: Owner::Unique,
        length: None,
    };
    let mut declare =
        |name: &str, params: Vec<(Type, Param)>, results: Vec<(Type, ResultMode)>, can_fail| {
            let (params, modes) = params.into_iter().unzip();
            let (results, kinds) = results.into_iter().unzip();
            let signature = Signature {
                params,
                results,
                effects: [Effect::Host, Effect::ReadMemory, Effect::WriteMemory].into(),
                can_fail,
            };
            let id = module.declare(name, signature).unwrap();
            let contract = Contract {
                params: modes,
                results: kinds,
            };
            contracts.insert(id, contract);
            id
        };
    let int = (Type::I64, Param::Scalar);
    let take = declare("take_v1", vec![int], vec![(BUFFER, owned)], false);
    let release = declare(
        "release_v1",
        vec![(BUFFER, Param::Release(Owner::Unique))],
        vec![],
        false,
    );
    let callee = declare(
        "callee",
        vec![
            (Type::BOOL, Param::Scalar),
            (BUFFER, Param::Read),
            (BUFFER, Param::Take(Owner::Unique)),
        ],
        vec![(BUFFER, owned)],
        true,
    );
    let caller = declare("caller", vec![int], vec![], true);
    let [in_callee, in_caller] = ["callee", "caller"].map(|operation| {
        module
            .add_failure_site(FailureSite {
                class: crate::FailureClass::Bounds,
                operation: operation.into(),
                message: None,
                origin: None,
            })
            .unwrap()
    });
    let fails = |b: &mut Builder<'_>, at, bad, site, lane| {
        let [fail, next] = [b.block(&[], plain())?, b.block(&[], plain())?];
        let (yes, no) = (Edge::new(fail, []), Edge::new(next, []));
        end(b, at, Terminator::Branch(bad, yes, no))?;
        end(b, fail, Terminator::Fail { site, lane })?;
        Ok::<_, Error>(next)
    };
    module
        .define(callee, plain(), |b| {
            let entry = b.entry();
            let [bad, _, taken] = *b.params(entry)? else {
                unreachable!()
            };
            let seven = one(b, entry, Op::Const(Constant::I64(7)))?;
            let next = fails(b, entry, bad, in_callee, Some(seven))?;
            end(b, next, Terminator::Return(vec![taken]))
        })
        .unwrap();
    module
        .define(caller, plain(), |b| {
            let mut at = b.entry();
            let code = b.params(at)?[0];

            let mut is = Vec::new();
            let mut owners = Vec::new();
            for n in 1..=4 {
                let n = one(b, at, Op::Const(Constant::I64(n)))?;
                is.push(one(b, at, Op::Compare(Compare::Eq, code, n))?);
                owners.push(one(b, at, Op::Call(take, vec![n]))?);
            }
            for call in [0, 1] {
                let success = b.block(&[BUFFER], plain())?;
                let term = Terminator::TryCall {
                    callee,
                    args: vec![is[call], owners[call], owners[call + 2]],
                    success,
                    cleanup: None,
                    sites: None,
                };
                end(b, at, term)?;
                at = success;
                if reads {
                    let returned = b.params(at)?[0];
                    one(b, at, Op::Len(returned))?;
                }
            }
            let next = fails(b, at, is[2], in_caller, None)?;
            end(b, next, Terminator::Return(vec![]))
        })
        .unwrap();
    (module, contracts, caller, [release])
}

#[test]
fn a_failed_call_releases_what_its_caller_still_owns() {
    // A call that fails releases what it took. Then its caller releases the
    // rest, and the newest owner goes first.
    const ORDER: [&str; 4] = ["4321", "3421", "4321", "4321"];
    for reads in [false, true] {
        let (module, contracts, caller, releases) = failing_calls(reads);
        let none = ScopeEnds::new();
        let lowered = insert(module.verify().unwrap(), &contracts, &releases, &none).unwrap();
        let verified = lowered.verify().unwrap();
        verified.verify_storage(&contracts).unwrap();
        assert_eq!(
            lowered,
            insert(verified, &contracts, &releases, &none).unwrap()
        );
        run_failing_calls(&lowered, caller, ORDER);
    }
}

/// Run `failing_calls` in both emitters and check the order of the releases.
fn run_failing_calls(module: &Module, caller: FunctionId, order: [&str; 4]) {
    let verified = module.verify().unwrap();
    let admitted: Vec<_> = module.functions[..2]
        .iter()
        .map(|f| (f.name.as_str(), &f.signature))
        .collect();
    let source = r#"
#include <assert.h>
#include <stdint.h>
#include <string.h>

extern uint32_t ENTRY(const uint64_t *, uint64_t *, uint64_t *);
static int64_t cells[5];
static int live[5];
static char order[8];
static int releases;

uint32_t take_v1(const uint64_t *args, uint64_t *results, uint64_t *failure) {
    (void)failure;
    live[args[0]]++;
    results[0] = (uint64_t)&cells[args[0]];
    results[1] = 1;
    return 0;
}

uint32_t release_v1(const uint64_t *args, uint64_t *results, uint64_t *failure) {
    (void)results;
    (void)failure;
    long owner = (int64_t *)args[0] - cells;
    assert(live[owner] == 1 && args[1] == 1);
    live[owner] = 0;
    order[releases++] = (char)('0' + owner);
    return 0;
}

int main(void) {
    const char *expected[] = {ORDER};
    const uint64_t records[][3] = {{9, 9, 9}, {0, 1, 7}, {0, 1, 7}, {1, 0, 0}};
    for (uint64_t code = 0; code < 4; code++) {
        uint64_t result = 5, failure[3] = {9, 9, 9};
        memset(order, 0, sizeof order);
        releases = 0;
        assert(ENTRY(&code, &result, failure) == (code != 0));
        assert(strcmp(order, expected[code]) == 0);
        assert(memcmp(failure, records[code], sizeof failure) == 0);
    }
    return 0;
}
"#
    .replace("ENTRY", &format!("tessera_fn_{}", caller.0))
    .replace("ORDER", &order.map(|one| format!("{one:?}")).join(", "));
    let dir = tempfile::tempdir().unwrap();
    #[cfg(feature = "native-cranelift")]
    {
        let path = |name: &str| dir.path().join(name);
        fs::write(path("main.c"), &source).unwrap();
        let object = crate::native_ssa::clif::emit(verified, &admitted).unwrap();
        fs::write(path("clif.o"), object).unwrap();
        let mut cc = Command::new("cc");
        cc.args(["-std=c11", "-Wall", "-Wextra", "-Werror"]);
        cc.args([path("main.c"), path("clif.o")]);
        let linked = cc.arg("-o").arg(path("clif")).output().unwrap();
        assert!(linked.status.success(), "{linked:?}");
        let run = Command::new(path("clif")).output().unwrap();
        assert!(run.status.success(), "Cranelift: {run:?}");
    }
    llvm::tests::with_llvm_runtime(dir.path(), verified, &admitted, &source);
}

#[test]
fn every_rule_for_the_cleanup_of_a_call_is_enforced() {
    let (module, contracts, id, releases) = failing_calls(false);
    let none = ScopeEnds::new();
    let module = insert(module.verify().unwrap(), &contracts, &releases, &none).unwrap();
    let body = module.functions[id.0].body.as_ref().unwrap();
    let calls: Vec<_> = body
        .blocks
        .iter()
        .enumerate()
        .filter_map(|(at, block)| match &block.exit.as_ref().unwrap().term {
            Terminator::TryCall { cleanup, .. } => Some((at, cleanup.as_ref().unwrap().target)),
            _ => None,
        })
        .collect();
    let [(first, one), (second, two)] = calls[..] else {
        panic!("{calls:?}")
    };
    let broken = Broken {
        module: module.clone(),
        contracts,
        id,
    };
    let enter = |blocks: &mut Vec<Block>, from: usize, target: Option<BlockId>| match term(
        &mut blocks[from],
    ) {
        Terminator::TryCall { cleanup, .. } => *cleanup = target.map(|at| Edge::new(at, [])),
        _ => unreachable!(),
    };
    // A failed call enters cleanup, not the rest of the program.
    let kind = broken.structure(|b| {
        let ordinary = b
            .iter()
            .position(|block| matches!(block.exit.as_ref().unwrap().term, Terminator::Return(_)));
        enter(b, second, Some(BlockId(id, ordinary.unwrap())));
    });
    assert_eq!(kind, Problem::InvalidCleanup);
    // The result of a call exists only if it succeeded.
    assert!(matches!(
        broken.structure(|b| {
            enter(b, first, Some(two));
            enter(b, second, Some(one));
        }),
        Problem::DoesNotDominate(_)
    ));
    // The second call has handed over what the first one's cleanup releases.
    let kind = broken.storage(|b| enter(b, second, Some(one)));
    assert!(matches!(kind, StorageProblem::JoinOwners(_)), "{kind:?}");
    // The caller must release what it still owns, and only that.
    let kind = broken.storage(|b| enter(b, second, None));
    assert!(matches!(kind, StorageProblem::LeakedOwner(_)), "{kind:?}");
    let kind = broken.storage(|b| match term(&mut b[first]) {
        Terminator::TryCall { args, .. } => args.swap(1, 2),
        _ => unreachable!(),
    });
    assert!(
        matches!(
            kind,
            StorageProblem::DeadBuffer(_) | StorageProblem::NotOwner(_)
        ),
        "{kind:?}"
    );
}

#[test]
fn only_oversized_functions_are_too_large() {
    assert_eq!(too_large(MAX_BLOCKS), None);
    let refusal = too_large(MAX_BLOCKS + 1).unwrap();
    assert!(refusal.contains("needs 200001 blocks") && refusal.contains("limit is 200000"));
}
