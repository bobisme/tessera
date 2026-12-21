# Choosing when to split linked chains

**Final.** Case `case-3f8`. Reviewed only by its author, in the same session (low independence); no one else has checked it.

## Answer

The join rule chose the smaller of the two solve counts on all 64 linked-chain layouts (`concl-3px`). The first rule looked for shared endpoints and succeeded on 14 of the 28 development layouts (`obs-194`). The revised rule also considers internal joins and succeeded on all 28 (`obs-2sy`).

## Evidence

Run `cargo run --release --example internal_questions` and compare the automatic column with the smaller of the joint and factored columns. Each planner has 10,000 solves available. The example checks all certificates and asserts equal question depths.

The last 36 rows cover two and four chains of lengths five through seven at every link position (`obs-2ao`). Summing those rows gives 16,921 joint solves, 10,908 factored and 10,668 automatic. See [first rule](controls.txt) and [revised rule](revised.txt).

## Limits

Solve counts do not measure elapsed time or predict arbitrary graphs. The additional layouts share the development family's structure. The comparison tests two fixed strategies; other strategies could use fewer solves.
