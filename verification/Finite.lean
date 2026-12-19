import Indexed

namespace Indexed

def contribution (f : Int → Int → Int) (x : Int) (ys : List Int) :=
  f x x + total ys (fun y => f x y + f y x)

theorem totalSnoc (f : Int → Int) (xs : List Int) (x : Int) :
    total (xs ++ [x]) f = total xs f + f x := by
  simp [total, List.sum_append]

theorem totalCons (f : Int → Int) (xs : List Int) (x : Int) :
    total (x :: xs) f = f x + total xs f := by
  simp [total]

theorem pairCons (f : Int → Int → Int) (x : Int) (ys : List Int) :
    pairs (x :: ys) f = pairs ys f + contribution f x ys := by
  simp only [pairs, contribution, totalCons, totalAdd]
  omega

theorem pairSnoc (f : Int → Int → Int) (x : Int) (ys : List Int) :
    pairs (ys ++ [x]) f = pairs ys f + contribution f x ys := by
  simp only [pairs, contribution, totalSnoc, totalAdd]
  omega

theorem slideScore (f : Int → Int → Int) (a b : Int) (ys : List Int) :
    pairs (a :: ys) f - contribution f a ys + contribution f b ys =
      pairs (ys ++ [b]) f := by
  rw [pairCons, pairSnoc]
  omega

-- Equal summaries agree after adjoining any common next value.
theorem extendEqual (f : Int → Int → Int) (xs ys : List Int) (x : Int)
    (score : pairs xs f = pairs ys f)
    (potential : ∀ z, contribution f z xs = contribution f z ys) :
    pairs (x :: xs) f = pairs (x :: ys) f ∧
      ∀ z, contribution f z (x :: xs) = contribution f z (x :: ys) := by
  constructor
  · rw [pairCons, pairCons, score, potential]
  · intro z
    have h := potential z
    simp only [contribution, totalCons] at *
    omega

theorem codeSlide (w : Int → Int) (a b : Int) (ys : List Int) :
    total (a :: ys) w - w a + w b = total (ys ++ [b]) w := by
  rw [totalCons, totalSnoc]
  omega

def words (alphabet : List Int) : Nat → List (List Int)
  | 0 => [[]]
  | w+1 => alphabet.flatMap fun x => (words alphabet w).map (x :: ·)

theorem coversWords (alphabet xs : List Int) (h : ∀ x ∈ xs, x ∈ alphabet) :
    xs ∈ words alphabet xs.length := by
  induction xs with
  | nil => simp [words]
  | cons x xs ih =>
    rw [List.length_cons, words]
    exact List.mem_flatMap.mpr ⟨x, h x (by simp),
      List.mem_map.mpr ⟨xs, ih (by grind), rfl⟩⟩

end Indexed
