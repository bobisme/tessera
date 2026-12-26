//! What num-bigint costs in bytes, beside wide-size with WIDE=none.
use num_bigint::BigInt;

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let read = |at: usize| words[at].parse::<BigInt>().unwrap();
    let (a, b) = (read(0), read(1));
    println!("{} {} {} {} {:?} {:?}", &a + &b, &a - &b, &a * &b, &a / &b, a.cmp(&b), i64::try_from(&a).ok());
}
