1. intervals.tes line 22: `<` becomes `≤`
   changed line: smaller(a, b) : Int × Int → Int ← if a ⟦≤⟧ b then a else b
2. intervals.tes line 24: `>` becomes `≥`
   changed line: larger(a, b) : Int × Int → Int ← if a ⟦≥⟧ b then a else b
3. intervals.tes line 68: `<` becomes `≤`
   changed line: match length(merged) ⟦≤⟧ 2
4. version.tes line 72: `<` becomes `≤`
   changed line: (Some(left), Some(right)) → if left ⟦≤⟧ right then Before else if left = right then Same else After
5. version.tes line 72: `=` becomes `≠`
   changed line: (Some(left), Some(right)) → if left < right then Before else if left ⟦≠⟧ right then Same else After
6. schedule.tes line 68: `<` becomes `≤`
   changed line: _ if hours.opens ⟦≤⟧ hours.closes → hours.opens ≤ time and time < hours.closes
7. wrap.tes line 40: `≤` becomes `<`
   changed line: if count ⟦<⟧ 0 then "" else iterate(line ↦ f"{line} ", count, "")
8. ledger.tes line 75: `-` becomes `+`
   changed line: Withdraw(from, amount) → if from = name then 0 ⟦+⟧ amount else 0
9. grade.tes line 27: `<` becomes `≤`
   changed line: if scores[index].points ⟦≤⟧ scores[best].points then index else best
10. grade.tes line 36: `<` becomes `≤`
   changed line: if length(scores) ⟦≤⟧ 2 then scores else seq.append(slice(0, lowest, scores), slice(lowest + 1, length(scores), scores))
11. grade.tes line 42: `>` becomes `≥`
   changed line: toInt(if nearest ⟦≥⟧ x then nearest - 1.0 else nearest)
12. grade.tes line 55: `<` becomes `≤`
   changed line: fold((low, score) ↦ if score.points ⟦≤⟧ low then score.points else low, scores[0].points, scores)
