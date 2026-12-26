use super::*;
use crate::{FailureClass, native_ssa::builder::Builder};

/// How the hand-made module below differs from one that is right.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Fault {
    None,
    Undeclared,
    Outside(i64),
    Step(i64),
    OtherValue,
    Limit(i64),
    NotLess,
    Unchecked,
    WrongEdge,
    BothEdges,
    Renames,
    NoCycle,
    Overlap,
    NoDepth,
}

/// `outer(n)` calls `f(n, 0)`. `f(n, d)` returns n at 0 and else calls
/// `f(n - 1, d + 1)`, or `g` if there are two, which calls `f`.
fn module(fault: Fault, members: usize) -> (Module, FunctionId) {
    let plain = Metadata::default;
    let mut m = Module::default();
    let site = |m: &mut Module, message: &str| {
        m.add_failure_site(FailureSite {
            class: FailureClass::ResourceLimit,
            operation: "call_depth".into(),
            message: Some(message.into()),
            origin: None,
        })
        .unwrap()
    };
    let deep = site(&mut m, "too deep");
    let signature = |params| Signature {
        params,
        results: vec![Type::I64],
        can_fail: true,
        ..Signature::default()
    };
    let outer = m.declare("outer", signature(vec![Type::I64])).unwrap();
    let own = if fault == Fault::NoDepth {
        vec![Type::I64, Type::F64]
    } else {
        vec![Type::I64, Type::I64]
    };
    let all: Vec<_> = (0..members)
        .map(|i| m.declare(format!("f{i}"), signature(own.clone())).unwrap())
        .collect();
    let constant = |b: &mut Builder<'_>, at, value| {
        Ok::<_, Error>(b.emit(at, Op::Const(Constant::I64(value)), plain())?[0])
    };
    let call = |b: &mut Builder<'_>, at, callee, args: Vec<ValueId>, sites| {
        let success = b.block(&[Type::I64], plain())?;
        let term = Terminator::TryCall {
            callee,
            args,
            success,
            cleanup: None,
            sites,
        };
        b.terminate(at, term, plain())?;
        let value = b.params(success)?[0];
        b.terminate(success, Terminator::Return(vec![value]), plain())
    };
    m.define(outer, plain(), |b| {
        let entry = b.entry();
        let n = b.params(entry)?[0];
        let depth = match fault {
            Fault::Outside(value) => constant(b, entry, value)?,
            Fault::OtherValue => n,
            Fault::NoDepth => b.emit(entry, Op::Const(Constant::F64(0)), plain())?[0],
            _ => constant(b, entry, 0)?,
        };
        call(b, entry, all[0], vec![n, depth], None)
    })
    .unwrap();
    for (i, &id) in all.iter().enumerate() {
        m.define(id, plain(), |b| {
            let entry = b.entry();
            let [n, depth] = b.params(entry)?[..] else {
                unreachable!()
            };
            let zero = constant(b, entry, 0)?;
            let last = b.emit(entry, Op::Compare(Compare::Eq, n, zero), plain())?[0];
            let [done, more, open, full] = [(); 4].map(|()| b.block(&[], plain()).unwrap());
            let branch = |c, a, z| Terminator::Branch(c, Edge::new(a, []), Edge::new(z, []));
            // Keep every block reachable, or that is the first complaint.
            let end = if fault == Fault::BothEdges {
                full
            } else {
                done
            };
            b.terminate(entry, branch(last, end, more), plain())?;
            b.terminate(done, Terminator::Return(vec![n]), plain())?;
            if matches!(fault, Fault::NoCycle | Fault::NoDepth) {
                b.terminate(more, branch(last, open, full), plain())?;
                b.terminate(open, Terminator::Return(vec![n]), plain())?;
                let term = Terminator::Fail {
                    site: deep,
                    lane: None,
                };
                return b.terminate(full, term, plain());
            }
            let limit = match fault {
                Fault::Limit(value) => value,
                _ => LAST,
            };
            let limit = constant(b, more, limit)?;
            let compare = if fault == Fault::NotLess {
                Compare::Le
            } else {
                Compare::Lt
            };
            let checked = if fault == Fault::Unchecked { n } else { depth };
            let room = b.emit(more, Op::Compare(compare, checked, limit), plain())?[0];
            let term = match fault {
                Fault::WrongEdge => branch(room, full, open),
                Fault::BothEdges => branch(room, open, open),
                _ => branch(room, open, full),
            };
            b.terminate(more, term, plain())?;
            let one = constant(b, open, 1)?;
            let by = match fault {
                Fault::Step(value) => constant(b, open, value)?,
                _ => one,
            };
            let next = b.emit(open, Op::WrapAdd(depth, by), plain())?[0];
            let less = b.emit(open, Op::WrapSub(n, one), plain())?[0];
            let sites = (fault == Fault::Renames).then_some(SiteShift {
                from: deep,
                to: deep,
                count: 1,
            });
            call(b, open, all[(i + 1) % all.len()], vec![less, next], sites)?;
            if fault != Fault::BothEdges {
                let term = Terminator::Fail {
                    site: deep,
                    lane: None,
                };
                b.terminate(full, term, plain())?;
            } else {
                b.terminate(full, Terminator::Jump(Edge::new(done, [])), plain())?;
            }
            Ok(())
        })
        .unwrap();
    }
    m.recursive = match fault {
        Fault::Undeclared => vec![],
        Fault::Overlap => vec![all.iter().copied().collect(), [all[0]].into()],
        _ => vec![all.iter().copied().collect()],
    };
    (m, outer)
}

fn problem(fault: Fault, members: usize) -> Option<Problem> {
    module(fault, members)
        .0
        .verify()
        .err()
        .map(|error| error.kind)
}

#[test]
fn a_declared_group_with_a_checked_depth_is_admitted() {
    for members in 1..=3 {
        assert_eq!(problem(Fault::None, members), None, "{members}");
    }
    let (m, outer) = module(Fault::None, 2);
    assert!(!m.is_recursive(outer) && m.is_recursive(FunctionId(outer.0 + 1)));
}

#[test]
fn every_other_cycle_is_refused() {
    let refused = |fault, expected: Problem| {
        for members in 1..=2 {
            assert_eq!(
                problem(fault, members),
                Some(expected),
                "{fault:?} {members}"
            );
        }
    };
    refused(Fault::Undeclared, Problem::RecursiveCall);
    let outside = Problem::RecursiveDepth("a call from outside passes the depth 0");
    refused(Fault::Outside(1), outside);
    refused(Fault::Outside(-1), outside);
    refused(Fault::OtherValue, outside);
    let deeper = Problem::RecursiveDepth("a call from inside passes its own depth plus 1");
    refused(Fault::Step(0), deeper);
    refused(Fault::Step(-1), deeper);
    refused(Fault::Step(2), deeper);
    let checked = Problem::RecursiveDepth("a call from inside follows a check of its own depth");
    refused(Fault::Limit(LAST + 1), checked);
    refused(Fault::Limit(i64::MAX), checked);
    refused(Fault::NotLess, checked);
    refused(Fault::Unchecked, checked);
    refused(Fault::WrongEdge, checked);
    refused(Fault::BothEdges, checked);
    let sites = Problem::RecursiveDepth("a call from inside renames no failure sites");
    refused(Fault::Renames, sites);
    let cycle = Problem::RecursiveGroup("its members do not all call each other");
    refused(Fault::NoCycle, cycle);
    let two = Problem::RecursiveGroup("a function belongs to two of them");
    refused(Fault::Overlap, two);
    let depth = Problem::RecursiveGroup("the last parameter of a member is its depth");
    refused(Fault::NoDepth, depth);
}

/// A group of one, `f0`, a second one, `a`, and plain functions between them:
/// `a` calls the first, each of them the next, and the last one `f0` at depth 0.
fn restarted(plain_functions: usize, member_calls: bool) -> Module {
    let plain = Metadata::default;
    let (mut m, outer) = module(Fault::None, 1);
    let mut next = outer;
    let signature = |params| Signature {
        params,
        results: vec![Type::I64],
        can_fail: true,
        ..Signature::default()
    };
    let call = |b: &mut Builder<'_>, at, callee, args| {
        let success = b.block(&[Type::I64], plain())?;
        let term = Terminator::TryCall {
            callee,
            args,
            success,
            cleanup: None,
            sites: None,
        };
        b.terminate(at, term, plain())?;
        Ok::<_, Error>(success)
    };
    // `outer` is the last of them.
    for i in 1..plain_functions {
        let id = m
            .declare(format!("h{i}"), signature(vec![Type::I64]))
            .unwrap();
        m.define(id, plain(), |b| {
            let entry = b.entry();
            let done = call(b, entry, next, b.params(entry)?.to_vec())?;
            let value = b.params(done)?.to_vec();
            b.terminate(done, Terminator::Return(value), plain())
        })
        .unwrap();
        next = id;
    }
    let a = m.declare("a", signature(vec![Type::I64; 2])).unwrap();
    m.define(a, plain(), |b| {
        let entry = b.entry();
        let [n, depth] = b.params(entry)?[..] else {
            unreachable!()
        };
        let limit = b.emit(entry, Op::Const(Constant::I64(LAST)), plain())?[0];
        let room = b.emit(entry, Op::Compare(Compare::Lt, depth, limit), plain())?[0];
        let [open, full] = [b.block(&[], plain())?, b.block(&[], plain())?];
        let branch = Terminator::Branch(room, Edge::new(open, []), Edge::new(full, []));
        b.terminate(entry, branch, plain())?;
        let fail = Terminator::Fail {
            site: SiteId(0),
            lane: None,
        };
        b.terminate(full, fail, plain())?;
        let one = b.emit(open, Op::Const(Constant::I64(1)), plain())?[0];
        let deeper = b.emit(open, Op::WrapAdd(depth, one), plain())?[0];
        let mut done = call(b, open, a, vec![n, deeper])?;
        if member_calls {
            done = call(b, done, next, vec![n])?;
        }
        b.terminate(done, Terminator::Return(vec![n]), plain())
    })
    .unwrap();
    m.recursive.push([a].into());
    m
}

/// The interpreter counts all calls together, whatever is between them.
#[test]
fn the_depth_does_not_start_again_behind_a_plain_function() {
    let why = "a function that a member reaches starts no other recursion";
    for count in 1..=3 {
        // The one that calls the member is named, however far away it is.
        let refused = restarted(count, true).verify().unwrap_err();
        assert_eq!(refused.kind, Problem::RecursiveDepth(why), "{count}");
        assert_eq!(refused.location, Location::function(FunctionId(0)));
        // If no member reaches them, they are calls from outside.
        restarted(count, false).verify().unwrap();
    }
    // A member may reach a plain function that calls no member.
    let mut m = restarted(2, true);
    let body = m.functions[0].body.as_mut().unwrap();
    let n = body.blocks[0].params[0];
    body.blocks[0].exit.as_mut().unwrap().term = Terminator::Return(vec![n]);
    body.blocks.truncate(1);
    // The result of the call has no definition any more.
    body.value_types.truncate(2);
    m.verify().unwrap();
}

/// Edit a module that is right.
fn edited(members: usize, edit: impl FnOnce(&mut Module, FunctionId)) -> Option<Problem> {
    let (mut m, outer) = module(Fault::None, members);
    edit(&mut m, outer);
    m.verify().err().map(|error| error.kind)
}

#[test]
fn a_group_has_members_that_can_fail_and_have_bodies() {
    let empty = edited(1, |m, _| m.recursive.push([].into()));
    assert_eq!(empty, Some(Problem::RecursiveGroup("it has no members")));
    let unknown = FunctionId(9);
    let absent = edited(1, |m, _| m.recursive.push([unknown].into()));
    assert_eq!(absent, Some(Problem::MissingFunction(unknown)));
    let external = edited(1, |m, _| {
        let signature = m.functions[1].signature.clone();
        let id = m.declare("nc_other_v1", signature).unwrap();
        m.recursive.push([id].into());
    });
    let why = "a member has no body";
    assert_eq!(external, Some(Problem::RecursiveGroup(why)));
    // The body of a member always has a failure, so its own check comes first
    // unless the group is looked at alone.
    let (mut m, _) = module(Fault::None, 1);
    m.functions[1].signature.can_fail = false;
    let why = "a member can fail at the greatest depth";
    let refused = of(&m).map_err(|error| error.kind);
    assert_eq!(refused, Err(Problem::RecursiveGroup(why)));
}

#[test]
fn a_member_is_only_called_with_an_edge_for_its_failure() {
    let (mut m, outer) = module(Fault::None, 1);
    let member = FunctionId(outer.0 + 1);
    let body = m.functions[outer.0].body.as_mut().unwrap();
    let depth = body.blocks[0].instructions[0].results[0];
    let args = vec![body.blocks[0].params[0], depth];
    let results = std::mem::take(&mut body.blocks[1].params);
    body.blocks[0].instructions.push(Instruction {
        op: Op::Call(member, args),
        results,
        metadata: Metadata::default(),
    });
    let next = Edge::new(BlockId(outer, 1), []);
    body.blocks[0].exit.as_mut().unwrap().term = Terminator::Jump(next);
    let groups = of(&m).unwrap();
    let body = m.functions[outer.0].body.as_ref().unwrap();
    let refused = depths(&groups, outer, body).map_err(|error| error.kind);
    assert_eq!(refused, Err(Problem::FallibleCall(member)));
    assert_eq!(m.verify().unwrap_err().kind, Problem::FallibleCall(member));
}

/// Two groups of one, where the first also calls the second.
fn between(edit: impl FnOnce(&mut Body)) -> Option<Problem> {
    let (mut m, outer) = module(Fault::None, 1);
    let (mut other, _) = module(Fault::None, 1);
    let second = FunctionId(m.functions.len());
    let mut function = other.functions.remove(1);
    function.name = "g".into();
    copy::rename(function.body.as_mut().unwrap(), |_| second);
    m.functions.push(function);
    m.recursive.push([second].into());
    // After the inner call, call the other one with the same depth.
    let first = FunctionId(outer.0 + 1);
    let body = m.functions[first.0].body.as_mut().unwrap();
    let call = body
        .blocks
        .iter()
        .find_map(|block| match &block.exit.as_ref().unwrap().term {
            Terminator::TryCall { args, success, .. } => Some((args.clone(), *success)),
            _ => None,
        });
    let (args, after) = call.unwrap();
    let returned = BlockId(first, body.blocks.len());
    let value = ValueId(first, body.value_types.len());
    body.value_types.push(Type::I64);
    let mut last = body.blocks[after.1].clone();
    last.params = vec![value];
    last.exit.as_mut().unwrap().term = Terminator::Return(vec![value]);
    body.blocks.push(last);
    body.blocks[after.1].exit.as_mut().unwrap().term = Terminator::TryCall {
        callee: second,
        args,
        success: returned,
        cleanup: None,
        sites: None,
    };
    edit(body);
    m.verify().err().map(|error| error.kind)
}

#[test]
fn a_call_into_another_group_goes_on_counting() {
    assert_eq!(between(|_| ()), None);
    let passed = |body: &mut Body, value: ValueId| {
        for block in &mut body.blocks {
            if let Terminator::TryCall { callee, args, .. } = &mut block.exit.as_mut().unwrap().term
                && callee.0 == 2
            {
                args[1] = value;
            }
        }
    };
    let deeper = Problem::RecursiveDepth("a call from inside passes its own depth plus 1");
    // Neither its own depth nor a new start.
    assert_eq!(
        between(|body| passed(body, body.blocks[0].params[1])),
        Some(deeper)
    );
    assert_eq!(
        between(|body| {
            let zero = body.blocks[0].instructions[0].results[0];
            passed(body, zero);
        }),
        Some(deeper)
    );
}

/// The launcher passes words that nobody has checked.
#[test]
fn an_opening_is_no_member() {
    let (m, outer) = module(Fault::None, 2);
    let verified = m.verify().unwrap();
    verified.openings([outer]).unwrap();
    let why = "the launcher calls no recursive function";
    for id in 1..=2 {
        let refused = verified.openings([outer, FunctionId(id)]).unwrap_err();
        assert_eq!(refused.kind, Problem::RecursiveDepth(why));
        assert_eq!(refused.location, Location::function(FunctionId(id)));
    }
}

/// A group is divided again when calls are gone.
#[test]
fn only_functions_that_call_each_other_stay_together() {
    let members = |m: &Module| m.recursive.clone();
    let (mut m, _) = module(Fault::None, 3);
    let whole = members(&m);
    assert_eq!(settle(&mut m), None);
    assert_eq!(members(&m), whole);
    // Let the last one call itself: nothing leads back to the others.
    let last = FunctionId(3);
    let redirect = |m: &mut Module, from: FunctionId, to: FunctionId| {
        let body = m.functions[from.0].body.as_mut().unwrap();
        for block in &mut body.blocks {
            if let Terminator::TryCall { callee, .. } = &mut block.exit.as_mut().unwrap().term {
                *callee = to;
            }
        }
    };
    redirect(&mut m, last, last);
    // The others pass a depth to it and are no members any more.
    assert_eq!(settle(&mut m), Some(FunctionId(2)));
    assert_eq!(members(&m), [[last].into()]);
    // Two that call each other, and one that calls them.
    let (mut m, _) = module(Fault::None, 3);
    redirect(&mut m, last, FunctionId(2));
    assert_eq!(settle(&mut m), Some(FunctionId(1)));
    assert_eq!(members(&m), [[FunctionId(2), last].into()]);
}

/// A module can declare a function whose body another one brings.
#[test]
fn a_body_joins_its_declaration() {
    use crate::native_ssa::{join::join_known, storage::Contracts};
    let (second, _) = module(Fault::None, 1);
    let member = FunctionId(1);
    let join = |signature: Signature, times: usize| {
        let mut first = Module::default();
        let id = first.declare("declared", signature).unwrap();
        let mut contracts = Contracts::new();
        let known = BTreeMap::from([(member, id)]);
        let mut result = Ok(vec![]);
        for _ in 0..times {
            let second = (second.clone(), Contracts::new());
            result = join_known((&mut first, &mut contracts), second, &known);
        }
        (result, first)
    };
    let signature = second.functions[member.0].signature.clone();
    let (moved, joined) = join(signature.clone(), 1);
    let moved = moved.unwrap();
    assert_eq!(moved[member.0], FunctionId(0));
    assert_eq!(joined.functions[0].name, "declared");
    joined.verify().unwrap();
    // The member still calls itself, under its new number.
    assert_eq!(joined.recursive, [[FunctionId(0)].into()]);
    let why = Problem::Internal("two modules disagree about a function of both");
    let refused = |signature, times| join(signature, times).0.unwrap_err().kind;
    assert_eq!(refused(signature.clone(), 2), why);
    let mut other = signature;
    other.results.push(Type::BOOL);
    assert_eq!(refused(other, 1), why);
}
