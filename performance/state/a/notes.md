# Sliding-window pair scores

Each score counts both orientations of every pair. Diagonal terms vanish.
With `Mk` the sum of the kth powers in the window, the Rust implementations
update each required sum once per slide.

1. **Energy fluctuation.** The pair cost is the squared difference of sample
   energies. A vibration monitor can use it to detect changes in amplitude
   while ignoring polarity reversals. The score is `2(w M4 − M2²)`.
2. **Energy-weighted spread.** Weight each squared sample difference by the
   product of the two energies. This highlights disagreement between strong
   readings while suppressing near-zero background. The score is
   `2(M2 M4 − M3²)`.
3. **Cubic response contrast.** Multiply squared input separation by squared
   output separation for a sensor with a cubic response. This flags windows
   where large input swings produce especially large output swings. The
   score is `2(w M8 + M2 M6 − 2 M1 M7 − 2 M3 M5 + 2 M4²)`.
