//! Reads lines such as `atan2 3ff0000000000000 4000000000000000` and prints the
//! bits of each result. `tests/std_f64.rs` compiles it with a changed `pxfm`.
use std::io::BufRead;

fn main() {
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let words: Vec<_> = line.split(' ').collect();
        let number = |at: usize| f64::from_bits(u64::from_str_radix(words[at], 16).unwrap());
        let result = match words[0] {
            "power" => pxfm::f_pow(number(1), number(2)),
            "atan2" => pxfm::f_atan2(number(1), number(2)),
            name => {
                let function = match name {
                    "exp" => pxfm::f_exp,
                    "ln" => pxfm::f_log,
                    "log2" => pxfm::f_log2,
                    "log10" => pxfm::f_log10,
                    "sin" => pxfm::f_sin,
                    "cos" => pxfm::f_cos,
                    "tan" => pxfm::f_tan,
                    "asin" => pxfm::f_asin,
                    "acos" => pxfm::f_acos,
                    "atan" => pxfm::f_atan,
                    "tanh" => pxfm::f_tanh,
                    _ => panic!("{name}"),
                };
                function(number(1))
            }
        };
        println!("{:016x}", result.to_bits());
    }
}
