Mean ← {(+´𝕩)÷≠𝕩}
Stats ← {m←Mean 𝕩 ⋄ m‿(Mean ×˜𝕩-m)}
Energy ← {+´×˜𝕩}
Measure ← {
  n←𝕩
  x←(256|73×↕n)-127
  ! (0.5‿5461.25)≡Stats x
  ! (5461.5×n)=Energy x
  reps←1⌈⌊10000000÷n
  Summarize←{(1‿5‿9)⊏∧(1e9÷n)×𝕩}
  a←{𝕩 ⋄ reps Stats •_timed x}¨↕11
  b←{𝕩 ⋄ reps Energy •_timed x}¨↕11
  •Show ⟨n, Summarize a, Summarize b⟩
}
Measure¨4096‿1048576‿8388608
