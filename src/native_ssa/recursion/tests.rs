use super::*;
use crate::native_ssa::{
    eval,
    tests::{end, one, plain},
};

const LIMIT_SITE: SiteId = SiteId(0);
const NODE_SITE: SiteId = SiteId(1);
const INDEX_SITE: SiteId = SiteId(2);

fn tree() -> (Module, FunctionId) {
    let mut module = Module::default();
    let origin = module.add_origin(Origin {
        graph_slot: None,
        operation: Some(crate::SourceSpan {
            file: None,
            line: 5,
            start: 2,
            end: 10,
        }),
        inlined_at: vec![crate::SourceSpan {
            file: None,
            line: 9,
            start: 0,
            end: 8,
        }],
    });
    for (class, operation, message) in [
        (
            FailureClass::ResourceLimit,
            "call depth",
            "recursive call depth limit exceeded",
        ),
        (
            FailureClass::Arithmetic,
            "sum tree",
            "invalid node or integer overflow",
        ),
        (FailureClass::Bounds, "tree node", "invalid node index"),
    ] {
        module
            .add_failure_site(FailureSite {
                class,
                operation: operation.into(),
                message: Some(message.into()),
                origin: Some(origin),
            })
            .unwrap();
    }
    let id = module
        .declare(
            "sum tree",
            Signature {
                params: vec![Type::Buffer(Scalar::I64), Type::I64],
                results: vec![Type::I64],
                effects: [Effect::ReadMemory].into(),
                can_fail: true,
            },
        )
        .unwrap();
    module
        .define(id, plain(), |b| {
            let start = b.entry();
            let [nodes, index] = b.params(start)?[..] else {
                unreachable!()
            };
            let zero = one(b, start, Op::Const(Constant::I64(0)))?;
            let unit = one(b, start, Op::Const(Constant::I64(1)))?;
            let range = b.block(&[], plain())?;
            let load = b.block(&[], plain())?;
            let missing = b.block(&[], plain())?;
            let inspect = b.block(&[], plain())?;
            let left = b.block(&[], plain())?;
            let right = b.block(&[Type::I64], plain())?;
            let partial = b.block(&[Type::I64], plain())?;
            let total = b.block(&[], plain())?;
            let done = b.block(&[], plain())?;
            let bad_index = b.block(&[], plain())?;
            let bad_node = b.block(&[], plain())?;
            let negative = one(b, start, Op::Compare(Compare::Lt, index, zero))?;
            end(
                b,
                start,
                Terminator::Branch(negative, Edge::new(bad_index, []), Edge::new(range, [])),
            )?;
            let len = one(b, range, Op::Len(nodes))?;
            let exists = one(b, range, Op::Compare(Compare::Lt, index, len))?;
            end(
                b,
                range,
                Terminator::Branch(exists, Edge::new(load, []), Edge::new(missing, [])),
            )?;
            end(b, missing, Terminator::Return(vec![zero]))?;
            let values = b.emit(load, Op::Load(nodes, index), plain())?;
            end(
                b,
                load,
                Terminator::Branch(values[1], Edge::new(bad_index, []), Edge::new(inspect, [])),
            )?;
            let node = values[0];
            let bad = one(b, inspect, Op::Compare(Compare::Lt, node, zero))?;
            end(
                b,
                inspect,
                Terminator::Branch(bad, Edge::new(bad_node, []), Edge::new(left, [])),
            )?;
            let twice = one(b, left, Op::WrapAdd(index, index))?;
            let child = one(b, left, Op::WrapAdd(twice, unit))?;
            end(
                b,
                left,
                Terminator::TryCall {
                    callee: id,
                    args: vec![nodes, child],
                    success: right,
                    cleanup: None,
                    sites: None,
                },
            )?;
            let left_sum = b.params(right)?[0];
            let sibling = one(b, right, Op::WrapAdd(child, unit))?;
            end(
                b,
                right,
                Terminator::TryCall {
                    callee: id,
                    args: vec![nodes, sibling],
                    success: partial,
                    cleanup: None,
                    sites: None,
                },
            )?;
            let right_sum = b.params(partial)?[0];
            let pair = b.emit(
                partial,
                Op::Checked(Math::Add, left_sum, right_sum),
                plain(),
            )?;
            end(
                b,
                partial,
                Terminator::Branch(pair[1], Edge::new(bad_node, []), Edge::new(total, [])),
            )?;
            let sum = b.emit(total, Op::Checked(Math::Add, node, pair[0]), plain())?;
            end(
                b,
                total,
                Terminator::Branch(sum[1], Edge::new(bad_node, []), Edge::new(done, [])),
            )?;
            end(b, done, Terminator::Return(vec![sum[0]]))?;
            end(
                b,
                bad_index,
                Terminator::Fail {
                    site: INDEX_SITE,
                    lane: Some(index),
                },
            )?;
            end(
                b,
                bad_node,
                Terminator::Fail {
                    site: NODE_SITE,
                    lane: Some(index),
                },
            )
        })
        .unwrap();
    (module, id)
}

fn interpreted_tree(nodes: &[i64], depth: usize, index: usize) -> Result<i64, eval::EvalError> {
    let node_error = || eval::EvalError::Failed {
        site: NODE_SITE,
        lane: Some(index as i64),
    };
    if depth == 0 {
        return Err(eval::EvalError::Failed {
            site: LIMIT_SITE,
            lane: None,
        });
    }
    let Some(&node) = nodes.get(index) else {
        return Ok(0);
    };
    if node < 0 {
        return Err(node_error());
    }
    let left = interpreted_tree(nodes, depth - 1, index * 2 + 1)?;
    let right = interpreted_tree(nodes, depth - 1, index * 2 + 2)?;
    let pair = left.checked_add(right).ok_or_else(node_error)?;
    node.checked_add(pair).ok_or_else(node_error)
}

const CASES: &[&[i64]] = &[
    &[],
    &[3],
    &[3, 1, 4],
    &[1, 2, 3, 4, 5, 6, 7],
    &[1, 2, -3],
    &[1, -2, -3],
    &[1, i64::MAX, 0],
];

#[test]
fn finite_trees_depth_budget_and_nested_failure_match_ordered_reference() {
    let (module, id) = tree();
    assert!(matches!(
        module.verify(),
        Err(Error {
            kind: Problem::RecursiveCall,
            ..
        })
    ));
    for depth in [1, 2, 3, 4, MAX_DEPTH] {
        let (lowered, contracts) =
            lower(module.clone(), Contracts::new(), id, depth, LIMIT_SITE).unwrap();
        let verified = lowered.verify().unwrap();
        verified.verify_storage(&contracts).unwrap();
        for nodes in CASES {
            let args = [eval::Value::Buffer(0), Constant::I64(0).into()];
            let mut memory = [eval::Buffer {
                element: Scalar::I64,
                cells: nodes.iter().copied().map(Constant::I64).collect(),
            }];
            let expected =
                interpreted_tree(nodes, depth, 0).map(|sum| vec![Constant::I64(sum).into()]);
            let actual = eval::execute(verified, id, &args, &mut memory, eval::Limits::default());
            assert_eq!(actual.outcome, expected, "{nodes:?}, depth {depth}");
            if let Err(eval::EvalError::Failed { site, .. }) = actual.outcome {
                let failure = verified.static_failure(site).unwrap();
                assert_eq!(failure.declaration.unwrap().line, 5);
                assert_eq!(failure.call.unwrap().line, 9);
            }
            assert_eq!(
                memory[0].cells,
                nodes.iter().copied().map(Constant::I64).collect::<Vec<_>>()
            );
        }
    }
}

/// Of the calls that a recursive function makes of itself, the outermost names
/// the failure, because they keep the site. A shared body around it renames the
/// site to that of its own call.
#[test]
fn a_shared_body_names_its_call_and_recursion_does_not() {
    let (mut module, id) = tree();
    // The sites of the same steps at two calls of the body.
    for line in [21, 22] {
        let origin = module.add_origin(Origin {
            operation: Some(crate::SourceSpan {
                file: None,
                line,
                start: 0,
                end: 1,
            }),
            ..Origin::default()
        });
        for at in 0..3 {
            let mut site = module.failure_sites[at].clone();
            site.origin = Some(origin);
            module.add_failure_site(site).unwrap();
        }
    }
    let signature = module.functions[id.0].signature.clone();
    let call = |to: Option<usize>, callee, args, success| Terminator::TryCall {
        callee,
        args,
        success,
        cleanup: None,
        sites: to.map(|to| SiteShift {
            from: SiteId(0),
            to: SiteId(to),
            count: 3,
        }),
    };
    let (mut module, mut contracts) =
        lower(module, Contracts::new(), id, MAX_DEPTH, LIMIT_SITE).unwrap();
    let shared = module.declare("shared", signature.clone()).unwrap();
    let main = module.declare("main", signature).unwrap();
    contracts.insert(shared, contracts[&id].clone());
    contracts.insert(main, contracts[&id].clone());
    module
        .define(shared, plain(), |b| {
            let entry = b.entry();
            let args = b.params(entry)?.to_vec();
            let done = b.block(&[Type::I64], plain())?;
            end(b, entry, call(None, id, args, done))?;
            end(b, done, Terminator::Return(b.params(done)?.to_vec()))
        })
        .unwrap();
    // The second call starts at the left child.
    module
        .define(main, plain(), |b| {
            let entry = b.entry();
            let [nodes, index] = b.params(entry)?[..] else {
                unreachable!()
            };
            let next = b.block(&[Type::I64], plain())?;
            end(b, entry, call(Some(3), shared, vec![nodes, index], next))?;
            let done = b.block(&[Type::I64], plain())?;
            let first = b.params(next)?[0];
            end(b, next, call(Some(6), shared, vec![nodes, first], done))?;
            end(b, done, Terminator::Return(b.params(done)?.to_vec()))
        })
        .unwrap();
    let verified = module.verify().unwrap();
    verified.verify_storage(&contracts).unwrap();
    // The first call finds a bad leaf, or returns a bad index to the second.
    for (nodes, start, line, expected) in [
        (vec![1, 2, -3], 0, 21, NODE_SITE.0 + 3),
        (vec![0], -1, 21, INDEX_SITE.0 + 3),
        (vec![1, 0, 0, -1], 1, 21, NODE_SITE.0 + 3),
        (vec![-1, 0], 1, 22, NODE_SITE.0 + 6),
    ] {
        let args = [eval::Value::Buffer(0), Constant::I64(start).into()];
        let mut memory = [eval::Buffer {
            element: Scalar::I64,
            cells: nodes.iter().copied().map(Constant::I64).collect(),
        }];
        let run = eval::execute(verified, main, &args, &mut memory, eval::Limits::default());
        let Err(eval::EvalError::Failed { site, .. }) = run.outcome else {
            panic!("{nodes:?}: {:?}", run.outcome)
        };
        assert_eq!(site, SiteId(expected), "{nodes:?}");
        let failure = verified.static_failure(site).unwrap();
        assert_eq!(failure.declaration.unwrap().line, line);
    }
}

#[test]
fn refuses_unbounded_unsupported_or_unsafe_recursive_templates() {
    let (mut module, id) = tree();
    let refuse = |module: &Module, depth, site| {
        lower(module.clone(), Contracts::new(), id, depth, site).unwrap_err()
    };
    assert_eq!(refuse(&module, 0, LIMIT_SITE), Refusal::Depth);
    assert_eq!(refuse(&module, MAX_DEPTH + 1, LIMIT_SITE), Refusal::Depth);
    assert_eq!(refuse(&module, 2, NODE_SITE), Refusal::FailureSite);
    let mut cycle = module.clone();
    let frame = cycle.functions[id.0].body.as_mut().unwrap();
    let missing = frame.blocks.iter().position(|block| {
        matches!(block.exit.as_ref().unwrap().term, Terminator::Return(ref values) if values[0].1 == 2)
    }).unwrap();
    frame.blocks[missing].exit.as_mut().unwrap().term =
        Terminator::Jump(Edge::new(BlockId(id, missing), []));
    assert_eq!(refuse(&cycle, 2, LIMIT_SITE), Refusal::FrameCycle);
    let other = module
        .declare("other", module.functions[id.0].signature.clone())
        .unwrap();
    let body = module.functions[id.0].body.as_mut().unwrap();
    let call = body
        .blocks
        .iter_mut()
        .find_map(|block| {
            if let Some(Terminator::TryCall { callee, .. }) =
                block.exit.as_mut().map(|exit| &mut exit.term)
            {
                Some(callee)
            } else {
                None
            }
        })
        .unwrap();
    *call = other;
    assert_eq!(refuse(&module, 2, LIMIT_SITE), Refusal::UnsupportedCall);
    module.functions[id.0]
        .signature
        .effects
        .insert(Effect::Host);
    assert_eq!(refuse(&module, 2, LIMIT_SITE), Refusal::Frame);
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[test]
fn depth_and_nested_failure_cross_both_machine_abis() {
    use std::fmt::Write;
    let (module, id) = tree();
    let (lowered, _) = lower(module, Contracts::new(), id, 3, LIMIT_SITE).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut source = String::from(
        "#include <assert.h>\n#include <stdint.h>\nextern uint32_t tessera_fn_0(const uint64_t*, uint64_t*, uint64_t*);\nint main(void) {\n",
    );
    for nodes in CASES {
        let list = nodes
            .iter()
            .map(|&value| format!("{}ULL", value as u64))
            .collect::<Vec<_>>()
            .join(",");
        let count = nodes.len();
        if nodes.is_empty() {
            source.push_str("{ uint64_t args[]={0,0,0};\n");
        } else {
            writeln!(
                source,
                "{{ uint64_t nodes[]={{{list}}}, args[]={{(uintptr_t)nodes,{count},0}};"
            )
            .unwrap();
        }
        source.push_str("uint64_t out=99, failure[]={4,5,6};\n");
        match interpreted_tree(nodes, 3, 0) {
            Ok(sum) => writeln!(source, "assert(tessera_fn_0(args,&out,failure)==0 && out=={sum}ULL && failure[0]==4);").unwrap(),
            Err(eval::EvalError::Failed { site, lane }) => writeln!(
                source, "assert(tessera_fn_0(args,&out,failure)==1 && out==99 && failure[0]=={} && failure[1]=={} && failure[2]=={});",
                site.0, u8::from(lane.is_some()), lane.unwrap_or(0),
            ).unwrap(),
            other => panic!("{other:?}"),
        }
        source.push_str("}\n");
    }
    source.push_str("}\n");
    llvm::tests::with_llvm(dir.path(), &lowered, &source);
    #[cfg(feature = "native-cranelift")]
    {
        std::fs::write(dir.path().join("fixture.c"), source).unwrap();
        std::fs::write(
            dir.path().join("clif.o"),
            clif::emit(lowered.verify().unwrap(), &[]).unwrap(),
        )
        .unwrap();
        super::super::scalar_replay::run(dir.path(), "clif.o");
    }
}
