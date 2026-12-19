# Window scores

Each score includes both orders of every pair. Equal values, including the diagonal, contribute zero. The Rust implementations assume samples from −3 through 3 and width 23.

1. **Energy-weighted separation.** For a bipolar signal, weight squared sample differences by squared differences in instantaneous energy. This highlights jumps that change amplitude while ignoring pure polarity reversals. With `Sk` the sum of kth powers in the window, the score is `2(w S6 − 2 S1 S5 − S2 S4 + 2 S3²)`.
2. **Signed energy contrast.** Weight the squared energy difference by the product of the samples. Positive scores indicate that same-polarity pairs dominate the weighted contrast; negative scores indicate that opposite-polarity pairs dominate. This can distinguish patterns of asymmetric clipping. The factorization of the difference of squares leaves just `2(S1 S5 − S3²)`.
3. **Extreme spread.** The eighth power of the sample gap emphasizes windows containing excursions toward both limits of a sensor. A gap of six contributes 256 times as much as a gap of three. The implementation maintains an unordered total using seven frequency bins, removing the outgoing sample before scoring the incoming one, then doubles the total.
