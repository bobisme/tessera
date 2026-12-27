"""trial8.py: on top of trial7.py. A fused loop goes to its unfused form when a check fails, and that form must then fail. In a
general copy it does not. So the checks of a fused loop go over themselves."""
import os
os.chdir("/home/bob/src/tessera/.maw/workspaces/wide-code")
P = "src/native_ssa/clif.rs"
s = open(P).read()
def sub(a, b):
    global s
    assert s.count(a) == 1, (a, s.count(a))
    s = s.replace(a, b)
sub("        let limit = body.blocks.iter().map(|block| {", "        let mut limit: Vec<bool> = body.blocks.iter().map(|block| {")
sub('''                message.is_some_and(|text| text.contains("this Int needs more than 64 bits"))
            })
        });
''', '''                message.is_some_and(|text| text.contains("this Int needs more than 64 bits"))
            })
        }).collect();
        let mut fused = BTreeSet::new();
        for block in &body.blocks {
            if let Some(last) = block.instructions.last()
                && let Op::Checked(Math::Add | Math::Sub | Math::Mul, a, _) = last.op
                && body.value_types[a.1] == Type::I64
                && let Terminator::Branch(flag, yes, _) = &block.exit.as_ref().unwrap().term
                && *flag == last.results[1]
                && body.blocks[yes.target.1].exit.as_ref().unwrap().term.failure().is_none()
                && !matches!(body.blocks[yes.target.1].exit.as_ref().unwrap().term, Terminator::Unwind { .. })
            {
                limit[yes.target.1] = true;
                fused.insert(last.results[0].1);
            }
        }
''')
sub("            large = Some(found);\n", "            large = Some(found);\n            risky.extend(&fused);\n")
sub("limit: limit.collect(), live", "limit, live")
open(P, "w").write(s)
