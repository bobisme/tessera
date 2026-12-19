import Indexed

namespace Indexed

-- The coordinate update is independent of the learned polynomial.
theorem slideFeature (f : Int → Int) (old new : Int) (middle : List Int) :
    total (old :: middle) f - f old + f new = total (middle ++ [new]) f := by
  simp [total, List.sum_append]
  <;> omega

theorem changeFeature (a b : Int → Int) (c : Int) (xs : List Int) :
    total xs (fun x => a x + c * b x) - c * total xs b = total xs a := by
  rw [totalAdd, scale]
  omega

end Indexed
