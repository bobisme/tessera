//! Linux AMD64 leaf functions. rdi = data, rsi = length, rdx = output.
//! rax/xmm0 = accumulator, rcx/xmm1 = item, r8d = next field counts.
use super::Loop;

fn patch(code: &mut [u8], at: usize, to: usize) {
    code[at] = i8::try_from(to as isize - (at + 1) as isize).unwrap() as u8;
}

pub fn emit(plan: Loop) -> Vec<u8> {
    let mut c = vec![0x31, 0xc0]; // xor eax,eax
    if plan == Loop::Energy {
        c.extend([0x66, 0x0f, 0x57, 0xc0]);
    } // xorpd xmm0,xmm0
    if plan == Loop::Fields {
        c.extend([0x41, 0xb8, 1, 0, 0, 0]);
    } // mov r8d,1
    c.extend([0x48, 0x85, 0xf6, 0x74, 0]); // test rsi,rsi; jz done
    let body = c.len();
    let mut errors = vec![];
    match plan {
        Loop::Sum | Loop::Squares => {
            c.extend([0x48, 0x8b, 0x0f]); // mov rcx,[rdi]
            if plan == Loop::Squares {
                c.extend([0x48, 0x0f, 0xaf, 0xc9, 0x70, 0]); // imul rcx,rcx; jo
                errors.push(c.len() - 1);
            }
            c.extend([0x48, 0x01, 0xc8, 0x70, 0]); // add rax,rcx; jo
            errors.push(c.len() - 1);
        }
        Loop::Energy => {
            c.extend([0xf2, 0x0f, 0x10, 0x0f]); // movsd xmm1,[rdi]
            c.extend([0xf2, 0x0f, 0x59, 0xc9]); // mulsd xmm1,xmm1
            c.extend([0xf2, 0x0f, 0x58, 0xc1]); // addsd xmm0,xmm1
        }
        Loop::Fields => {
            c.extend([0x0f, 0xb6, 0x0f]); // movzx ecx,byte [rdi]
            c.extend([0x80, 0xf9, 32, 0x74, 0]); // space: leave pending flag unchanged
            let space = c.len() - 1;
            c.extend([0x80, 0xf9, 44, 0x75, 8]); // comma: reset, otherwise count pending
            c.extend([0x41, 0xb8, 1, 0, 0, 0, 0xeb, 6]);
            c.extend([0x4c, 0x01, 0xc0, 0x45, 0x31, 0xc0]); // add rax,r8; xor r8d,r8d
            let next = c.len();
            patch(&mut c, space, next);
        }
    }
    c.extend([0x48, 0x83, 0xc7, if plan == Loop::Fields { 1 } else { 8 }]); // advance
    c.extend([0x48, 0xff, 0xce, 0x75, 0]); // dec rsi; jnz body
    let done = c.len();
    patch(&mut c, done - 1, body);
    patch(&mut c, body - 1, done);
    if plan == Loop::Energy {
        c.extend([0xf2, 0x0f, 0x11, 0x02]);
    } else {
        c.extend([0x48, 0x89, 0x02]);
    }
    c.extend([0x31, 0xc0, 0xc3]); // return 0
    if !errors.is_empty() {
        let overflow = c.len();
        for at in errors {
            patch(&mut c, at, overflow);
        }
        c.extend([0xb8, 1, 0, 0, 0, 0xc3]); // return 1
    }
    c
}
