//! Random well-typed programs, compared between `tessera run` and native builds,
//! or between two versions of `tessera` (bn-7uex7).
//!
//! A program is data ([`program`]) that [`generate`] makes from a seed, and only
//! [`print`] knows the notation. [`compare`] puts many functions into one file, so
//! that one build tests all of them, and [`shrink`] makes a finding smaller.
#![allow(dead_code)] // The suite and the example use different parts.
pub mod compare;
pub mod generate;
pub mod print;
pub mod program;
pub mod shrink;

use compare::{Report, Tools};
use generate::{Random, input};

/// Make the program of this seed and compare it on this many inputs.
pub fn trial(tools: &Tools, seed: u64, functions: usize, inputs: usize) -> Report {
    let program = generate::program(seed, functions, tools.lists);
    let mut random = Random::new(!seed);
    let inputs: Vec<_> = (0..inputs)
        .map(|which| input(&mut random, &program.pool, which))
        .collect();
    tools.compare(seed, program, &inputs)
}
