requires input nonempty
ensures result ∈ input
ensures count(input < result) ≤ length(input) ÷ 2
ensures count(input > result) ≤ length(input) ÷ 2
