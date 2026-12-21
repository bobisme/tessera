## Solved cases (expansion and Lean pass)

| family | arm | 6 | 11 | 16 | 24 | 64 |
|---|---|---|---|---|---|---|
| trees | cold | 0/12 | 0/12 | 0/12 | 0/12 | 12/12 |
| trees | bookA | 0/12 | 0/12 | 0/12 | 0/12 | 12/12 |
| trees | bookB | 0/12 | 0/12 | 0/12 | 0/12 | 12/12 |
| trees | short | 12/12 | 12/12 | 12/12 | 12/12 | 12/12 |
| trees | short9 | 12/12 | 12/12 | 12/12 | 12/12 | 12/12 |
| trees | short3 | 5/12 | 8/12 | 11/12 | 11/12 | 11/12 |
| powers | cold | 0/12 | 4/12 | 4/12 | 4/12 | 12/12 |
| powers | bookA | 1/12 | 4/12 | 4/12 | 4/12 | 12/12 |
| powers | bookB | 0/12 | 4/12 | 4/12 | 4/12 | 12/12 |
| powers | short | 11/12 | 12/12 | 12/12 | 12/12 | 12/12 |
| powers | short9 | 7/12 | 12/12 | 12/12 | 12/12 | 12/12 |
| powers | short3 | 0/12 | 1/12 | 9/12 | 10/12 | 10/12 |
| dense | cold | 0/12 | 0/12 | 0/12 | 0/12 | 12/12 |
| dense | bookA | 0/12 | 0/12 | 0/12 | 0/12 | 12/12 |
| dense | bookB | 0/12 | 0/12 | 0/12 | 0/12 | 12/12 |
| dense | short | 12/12 | 12/12 | 12/12 | 12/12 | 12/12 |
| dense | short9 | 12/12 | 12/12 | 12/12 | 12/12 | 12/12 |
| dense | short3 | 0/12 | 10/12 | 10/12 | 10/12 | 10/12 |
| scaled | cold | 0/12 | 0/12 | 0/12 | 2/12 | 12/12 |
| scaled | bookA | 0/12 | 0/12 | 0/12 | 2/12 | 12/12 |
| scaled | bookB | 0/12 | 0/12 | 0/12 | 2/12 | 12/12 |
| scaled | short | 4/12 | 12/12 | 12/12 | 12/12 | 12/12 |
| scaled | short9 | 0/12 | 2/12 | 12/12 | 12/12 | 12/12 |
| scaled | short3 | 0/12 | 0/12 | 0/12 | 0/12 | 0/12 |
| outside | cold | 0/12 | 0/12 | 0/12 | 0/12 | 0/12 |
| outside | bookA | 0/12 | 0/12 | 0/12 | 0/12 | 0/12 |
| outside | bookB | 0/12 | 0/12 | 0/12 | 0/12 | 0/12 |
| outside | short | 0/12 | 0/12 | 0/12 | 0/12 | 0/12 |
| outside | short9 | 0/12 | 0/12 | 0/12 | 0/12 | 0/12 |
| outside | short3 | 0/12 | 0/12 | 0/12 | 0/12 | 0/12 |
| controls | cold | 0/6 | 0/6 | 0/6 | 0/6 | 6/6 |
| controls | bookA | 0/6 | 0/6 | 0/6 | 0/6 | 6/6 |
| controls | bookB | 0/6 | 0/6 | 0/6 | 0/6 | 6/6 |
| controls | short | 6/6 | 6/6 | 6/6 | 6/6 | 6/6 |
| controls | short9 | 6/6 | 6/6 | 6/6 | 6/6 | 6/6 |
| controls | short3 | 1/6 | 6/6 | 6/6 | 6/6 | 6/6 |

## Accepted formulas that failed a check

- case 11 trees short3 budget 11: WRONG `-2·S0·S3 + 2·S0·S5 + 2·S0·S7 + 2·S0·S9 + 3·S1·S2 + 1·S1·S3 + -2·S1·S4 + 2·S1·S5 + 2·S1·S6 + -1·S2·S3 + 4·S2·S4 + 2·S2·S5 + -1·S2·S7 + 1·S3·S3 + 1·S3·S4 + -3·S3·S5 + -1·S3·S6 + -1·S3·S7 + 2·S4·S5 + 1·S5·S5`
- case 11 trees short3 budget 16: WRONG `-2·S0·S3 + 2·S0·S5 + 2·S0·S7 + 2·S0·S9 + 3·S1·S2 + 1·S1·S3 + -2·S1·S4 + 2·S1·S5 + 2·S1·S6 + -1·S2·S3 + 4·S2·S4 + 2·S2·S5 + -1·S2·S7 + 1·S3·S3 + 1·S3·S4 + -3·S3·S5 + -1·S3·S6 + -1·S3·S7 + 2·S4·S5 + 1·S5·S5`
- case 11 trees short3 budget 24: WRONG `-2·S0·S3 + 2·S0·S5 + 2·S0·S7 + 2·S0·S9 + 3·S1·S2 + 1·S1·S3 + -2·S1·S4 + 2·S1·S5 + 2·S1·S6 + -1·S2·S3 + 4·S2·S4 + 2·S2·S5 + -1·S2·S7 + 1·S3·S3 + 1·S3·S4 + -3·S3·S5 + -1·S3·S6 + -1·S3·S7 + 2·S4·S5 + 1·S5·S5`
- case 11 trees short3 budget 64: WRONG `-2·S0·S3 + 2·S0·S5 + 2·S0·S7 + 2·S0·S9 + 3·S1·S2 + 1·S1·S3 + -2·S1·S4 + 2·S1·S5 + 2·S1·S6 + -1·S2·S3 + 4·S2·S4 + 2·S2·S5 + -1·S2·S7 + 1·S3·S3 + 1·S3·S4 + -3·S3·S5 + -1·S3·S6 + -1·S3·S7 + 2·S4·S5 + 1·S5·S5`
- case 23 powers short3 budget 24: WRONG `2·S0·S8 + 36·S1·S3 + -16·S1·S7 + 56·S2·S6 + -49·S3·S3 + -98·S3·S5 + -1·S3·S7 + 70·S4·S4`
- case 23 powers short3 budget 64: WRONG `2·S0·S8 + 36·S1·S3 + -16·S1·S7 + 56·S2·S6 + -49·S3·S3 + -98·S3·S5 + -1·S3·S7 + 70·S4·S4`
- case 24 powers short3 budget 24: WRONG `-1·S0·S5 + 2·S0·S8 + -1·S0·S10 + 36·S1·S3 + -16·S1·S7 + -5·S1·S8 + -5·S2·S4 + 46·S2·S6 + -49·S3·S3 + -10·S3·S4 + -98·S3·S5 + -1·S3·S7 + 70·S4·S4`
- case 24 powers short3 budget 64: WRONG `-1·S0·S5 + 2·S0·S8 + -1·S0·S10 + 36·S1·S3 + -16·S1·S7 + -5·S1·S8 + -5·S2·S4 + 46·S2·S6 + -49·S3·S3 + -10·S3·S4 + -98·S3·S5 + -1·S3·S7 + 70·S4·S4`
- case 28 dense short3 budget 11: WRONG `-1·S0·S1 + 1·S0·S2 + 2·S0·S3 + 2·S0·S4 + -2·S0·S6 + 3·S0·S7 + 1·S0·S8 + -2·S0·S9 + 1·S1·S1 + 1·S1·S2 + -1·S1·S4 + -1·S1·S6 + -1·S1·S7 + 1·S1·S8 + -2·S1·S9 + -2·S2·S4 + 1·S2·S5 + 1·S2·S6 + 1·S2·S7 + -1·S2·S8 + 2·S3·S3 + -3·S3·S4 + -3·S3·S5 + -2·S3·S6 + 1·S3·S7 + 1·S4·S4 + -1·S4·S5 + -1·S5·S5`
- case 28 dense short3 budget 16: WRONG `-1·S0·S1 + 1·S0·S2 + 2·S0·S3 + 2·S0·S4 + -2·S0·S6 + 3·S0·S7 + 1·S0·S8 + -2·S0·S9 + 1·S1·S1 + 1·S1·S2 + -1·S1·S4 + -1·S1·S6 + -1·S1·S7 + 1·S1·S8 + -2·S1·S9 + -2·S2·S4 + 1·S2·S5 + 1·S2·S6 + 1·S2·S7 + -1·S2·S8 + 2·S3·S3 + -3·S3·S4 + -3·S3·S5 + -2·S3·S6 + 1·S3·S7 + 1·S4·S4 + -1·S4·S5 + -1·S5·S5`
- case 28 dense short3 budget 24: WRONG `-1·S0·S1 + 1·S0·S2 + 2·S0·S3 + 2·S0·S4 + -2·S0·S6 + 3·S0·S7 + 1·S0·S8 + -2·S0·S9 + 1·S1·S1 + 1·S1·S2 + -1·S1·S4 + -1·S1·S6 + -1·S1·S7 + 1·S1·S8 + -2·S1·S9 + -2·S2·S4 + 1·S2·S5 + 1·S2·S6 + 1·S2·S7 + -1·S2·S8 + 2·S3·S3 + -3·S3·S4 + -3·S3·S5 + -2·S3·S6 + 1·S3·S7 + 1·S4·S4 + -1·S4·S5 + -1·S5·S5`
- case 28 dense short3 budget 64: WRONG `-1·S0·S1 + 1·S0·S2 + 2·S0·S3 + 2·S0·S4 + -2·S0·S6 + 3·S0·S7 + 1·S0·S8 + -2·S0·S9 + 1·S1·S1 + 1·S1·S2 + -1·S1·S4 + -1·S1·S6 + -1·S1·S7 + 1·S1·S8 + -2·S1·S9 + -2·S2·S4 + 1·S2·S5 + 1·S2·S6 + 1·S2·S7 + -1·S2·S8 + 2·S3·S3 + -3·S3·S4 + -3·S3·S5 + -2·S3·S6 + 1·S3·S7 + 1·S4·S4 + -1·S4·S5 + -1·S5·S5`
- case 31 dense short3 budget 11: WRONG `-2·S0·S2 + 1·S0·S6 + 4·S0·S7 + 1·S0·S9 + 2·S0·S10 + -1·S1·S1 + 1·S1·S3 + -2·S1·S4 + -3·S1·S5 + 1·S1·S7 + 1·S1·S8 + -2·S1·S9 + -2·S2·S2 + -2·S2·S4 + -2·S2·S5 + 1·S2·S6 + -1·S2·S7 + -2·S2·S8 + 2·S4·S4 + 3·S4·S5 + 2·S4·S6`
- case 31 dense short3 budget 16: WRONG `-2·S0·S2 + 1·S0·S6 + 4·S0·S7 + 1·S0·S9 + 2·S0·S10 + -1·S1·S1 + 1·S1·S3 + -2·S1·S4 + -3·S1·S5 + 1·S1·S7 + 1·S1·S8 + -2·S1·S9 + -2·S2·S2 + -2·S2·S4 + -2·S2·S5 + 1·S2·S6 + -1·S2·S7 + -2·S2·S8 + 2·S4·S4 + 3·S4·S5 + 2·S4·S6`
- case 31 dense short3 budget 24: WRONG `-2·S0·S2 + 1·S0·S6 + 4·S0·S7 + 1·S0·S9 + 2·S0·S10 + -1·S1·S1 + 1·S1·S3 + -2·S1·S4 + -3·S1·S5 + 1·S1·S7 + 1·S1·S8 + -2·S1·S9 + -2·S2·S2 + -2·S2·S4 + -2·S2·S5 + 1·S2·S6 + -1·S2·S7 + -2·S2·S8 + 2·S4·S4 + 3·S4·S5 + 2·S4·S6`
- case 31 dense short3 budget 64: WRONG `-2·S0·S2 + 1·S0·S6 + 4·S0·S7 + 1·S0·S9 + 2·S0·S10 + -1·S1·S1 + 1·S1·S3 + -2·S1·S4 + -3·S1·S5 + 1·S1·S7 + 1·S1·S8 + -2·S1·S9 + -2·S2·S2 + -2·S2·S4 + -2·S2·S5 + 1·S2·S6 + -1·S2·S7 + -2·S2·S8 + 2·S4·S4 + 3·S4·S5 + 2·S4·S6`
- case 37 scaled short3 budget 24: WRONG `108·S0·S1 + -324·S0·S2 + 133·S0·S3 + -277·S0·S4 + 91·S0·S5 + -224·S0·S6 + -17·S0·S7 + 37·S0·S8 + 1·S0·S9 + -2·S0·S10 + -324·S1·S1 + -336·S1·S3 + -224·S1·S5 + 37·S1·S7 + -2·S1·S9 + 72·S2·S2 + -98·S2·S4 + -425·S2·S6 + -2·S2·S8 + -196·S3·S3 + 56·S3·S5 + -4·S3·S7`
- case 37 scaled short3 budget 64: WRONG `108·S0·S1 + -324·S0·S2 + 133·S0·S3 + -277·S0·S4 + 91·S0·S5 + -224·S0·S6 + -17·S0·S7 + 37·S0·S8 + 1·S0·S9 + -2·S0·S10 + -324·S1·S1 + -336·S1·S3 + -224·S1·S5 + 37·S1·S7 + -2·S1·S9 + 72·S2·S2 + -98·S2·S4 + -425·S2·S6 + -2·S2·S8 + -196·S3·S3 + 56·S3·S5 + -4·S3·S7`
- case 38 scaled short3 budget 24: WRONG `-200·S0·S1 + -150·S0·S3 + -112·S0·S5 + 50·S0·S7 + -4·S0·S9 + -108·S1·S1 + -108·S1·S2 + -89·S1·S3 + -98·S1·S4 + -42·S1·S5 + 28·S1·S6 + 3·S1·S7 + -2·S1·S8 + -241·S2·S3 + -535·S2·S5 + 5·S2·S7 + -49·S3·S3 + 14·S3·S5 + -1·S3·S7`
- case 38 scaled short3 budget 64: WRONG `-200·S0·S1 + -150·S0·S3 + -112·S0·S5 + 50·S0·S7 + -4·S0·S9 + -108·S1·S1 + -108·S1·S2 + -89·S1·S3 + -98·S1·S4 + -42·S1·S5 + 28·S1·S6 + 3·S1·S7 + -2·S1·S8 + -241·S2·S3 + -535·S2·S5 + 5·S2·S7 + -49·S3·S3 + 14·S3·S5 + -1·S3·S7`
- case 39 scaled short3 budget 24: WRONG `144·S0·S1 + -108·S0·S2 + 164·S0·S3 + -105·S0·S4 + 165·S0·S5 + -79·S0·S6 + 136·S0·S7 + -95·S0·S8 + -10·S0·S9 + 7·S0·S10 + -144·S1·S1 + -180·S1·S2 + -128·S1·S3 + -175·S1·S4 + -135·S1·S5 + -98·S1·S6 + -150·S1·S7 + 7·S1·S8 + 11·S1·S9 + -98·S2·S3 + 28·S2·S5 + -2·S2·S7 + -98·S3·S3 + 28·S3·S5 + -2·S3·S7`
- case 39 scaled short3 budget 64: WRONG `144·S0·S1 + -108·S0·S2 + 164·S0·S3 + -105·S0·S4 + 165·S0·S5 + -79·S0·S6 + 136·S0·S7 + -95·S0·S8 + -10·S0·S9 + 7·S0·S10 + -144·S1·S1 + -180·S1·S2 + -128·S1·S3 + -175·S1·S4 + -135·S1·S5 + -98·S1·S6 + -150·S1·S7 + 7·S1·S8 + 11·S1·S9 + -98·S2·S3 + 28·S2·S5 + -2·S2·S7 + -98·S3·S3 + 28·S3·S5 + -2·S3·S7`
- case 40 scaled short3 budget 24: WRONG `72·S0·S1 + 72·S0·S2 + 82·S0·S3 + 10·S0·S4 + 93·S0·S5 + -119·S0·S6 + 68·S0·S7 + -492·S0·S8 + -5·S0·S9 + -3·S0·S10 + 382·S1·S2 + 294·S1·S4 + -84·S1·S6 + 6·S1·S8 + 294·S2·S3 + -84·S2·S5 + 6·S2·S7 + -485·S3·S6`
- case 40 scaled short3 budget 64: WRONG `72·S0·S1 + 72·S0·S2 + 82·S0·S3 + 10·S0·S4 + 93·S0·S5 + -119·S0·S6 + 68·S0·S7 + -492·S0·S8 + -5·S0·S9 + -3·S0·S10 + 382·S1·S2 + 294·S1·S4 + -84·S1·S6 + 6·S1·S8 + 294·S2·S3 + -84·S2·S5 + 6·S2·S7 + -485·S3·S6`
- case 41 scaled short3 budget 24: WRONG `72·S0·S2 + 27·S0·S4 + 28·S0·S6 + -2·S0·S8 + -656·S0·S9 + -180·S1·S1 + 72·S1·S2 + -151·S1·S3 + -147·S1·S4 + -119·S1·S5 + -744·S1·S6 + 19·S1·S7 + -3·S1·S8 + -1·S1·S9 + 49·S2·S3 + -14·S2·S5 + 1·S2·S7 + -172·S3·S3 + -168·S3·S5 + 12·S3·S7`
- case 41 scaled short3 budget 64: WRONG `72·S0·S2 + 27·S0·S4 + 28·S0·S6 + -2·S0·S8 + -656·S0·S9 + -180·S1·S1 + 72·S1·S2 + -151·S1·S3 + -147·S1·S4 + -119·S1·S5 + -744·S1·S6 + 19·S1·S7 + -3·S1·S8 + -1·S1·S9 + 49·S2·S3 + -14·S2·S5 + 1·S2·S7 + -172·S3·S3 + -168·S3·S5 + 12·S3·S7`
- case 42 scaled short3 budget 24: WRONG `-36·S0·S1 + -48·S0·S3 + 27·S0·S5 + 198·S0·S7 + -15·S0·S9 + -266·S1·S1 + 108·S1·S2 + -277·S1·S3 + 84·S1·S4 + -161·S1·S5 + 56·S1·S6 + 85·S1·S7 + -4·S1·S8 + -7·S1·S9 + 49·S2·S3 + -14·S2·S5 + 1·S2·S7 + -147·S3·S3 + 42·S3·S5 + -3·S3·S7`
- case 42 scaled short3 budget 64: WRONG `-36·S0·S1 + -48·S0·S3 + 27·S0·S5 + 198·S0·S7 + -15·S0·S9 + -266·S1·S1 + 108·S1·S2 + -277·S1·S3 + 84·S1·S4 + -161·S1·S5 + 56·S1·S6 + 85·S1·S7 + -4·S1·S8 + -7·S1·S9 + 49·S2·S3 + -14·S2·S5 + 1·S2·S7 + -147·S3·S3 + 42·S3·S5 + -3·S3·S7`
- case 43 scaled short3 budget 24: WRONG `-180·S0·S1 + 99·S0·S2 + -131·S0·S3 + 137·S0·S4 + -119·S0·S5 + 77·S0·S6 + 19·S0·S7 + -37·S0·S8 + 956·S0·S9 + 3·S0·S10 + -169·S1·S8`
- case 43 scaled short3 budget 64: WRONG `-180·S0·S1 + 99·S0·S2 + -131·S0·S3 + 137·S0·S4 + -119·S0·S5 + 77·S0·S6 + 19·S0·S7 + -37·S0·S8 + 956·S0·S9 + 3·S0·S10 + -169·S1·S8`
- case 44 scaled short3 budget 24: WRONG `108·S0·S1 + -572·S0·S2 + 33·S0·S3 + -536·S0·S4 + -203·S0·S5 + -391·S0·S6 + -890·S0·S7 + -64·S0·S8 + -5·S0·S9 + 4·S0·S10 + 235·S1·S1 + 215·S1·S3 + 140·S1·S5 + -73·S1·S7 + 6·S1·S9 + 147·S3·S3 + -42·S3·S5 + 3·S3·S7`
- case 44 scaled short3 budget 64: WRONG `108·S0·S1 + -572·S0·S2 + 33·S0·S3 + -536·S0·S4 + -203·S0·S5 + -391·S0·S6 + -890·S0·S7 + -64·S0·S8 + -5·S0·S9 + 4·S0·S10 + 235·S1·S1 + 215·S1·S3 + 140·S1·S5 + -73·S1·S7 + 6·S1·S9 + 147·S3·S3 + -42·S3·S5 + 3·S3·S7`
- case 45 scaled short3 budget 24: WRONG `-295·S0·S1 + -72·S0·S2 + -287·S0·S3 + -46·S0·S4 + -189·S0·S5 + 168·S0·S6 + 87·S0·S7 + 582·S0·S8 + -7·S0·S9 + 4·S0·S10 + 72·S1·S1 + -398·S1·S2 + 46·S1·S3 + -245·S1·S4 + 28·S1·S5 + 70·S1·S6 + -2·S1·S7 + -5·S1·S8 + -294·S2·S3 + 84·S2·S5 + -6·S2·S7 + -196·S3·S3 + -867·S3·S5 + -4·S3·S7`
- case 45 scaled short3 budget 64: WRONG `-295·S0·S1 + -72·S0·S2 + -287·S0·S3 + -46·S0·S4 + -189·S0·S5 + 168·S0·S6 + 87·S0·S7 + 582·S0·S8 + -7·S0·S9 + 4·S0·S10 + 72·S1·S1 + -398·S1·S2 + 46·S1·S3 + -245·S1·S4 + 28·S1·S5 + 70·S1·S6 + -2·S1·S7 + -5·S1·S8 + -294·S2·S3 + 84·S2·S5 + -6·S2·S7 + -196·S3·S3 + -867·S3·S5 + -4·S3·S7`
- case 46 scaled short3 budget 24: WRONG `-415·S0·S1 + -108·S0·S2 + -362·S0·S3 + -80·S0·S4 + -245·S0·S5 + -91·S0·S6 + 112·S0·S7 + 17·S0·S8 + -9·S0·S9 + -1·S0·S10 + 247·S1·S1 + 252·S1·S2 + 215·S1·S3 + 254·S1·S4 + 140·S1·S5 + 154·S1·S6 + -73·S1·S7 + -11·S1·S8 + 6·S1·S9 + 196·S2·S3 + -56·S2·S5 + 4·S2·S7 + 147·S3·S3 + -42·S3·S5 + 3·S3·S7`
- case 46 scaled short3 budget 64: WRONG `-415·S0·S1 + -108·S0·S2 + -362·S0·S3 + -80·S0·S4 + -245·S0·S5 + -91·S0·S6 + 112·S0·S7 + 17·S0·S8 + -9·S0·S9 + -1·S0·S10 + 247·S1·S1 + 252·S1·S2 + 215·S1·S3 + 254·S1·S4 + 140·S1·S5 + 154·S1·S6 + -73·S1·S7 + -11·S1·S8 + 6·S1·S9 + 196·S2·S3 + -56·S2·S5 + 4·S2·S7 + 147·S3·S3 + -42·S3·S5 + 3·S3·S7`
- case 47 scaled short3 budget 24: WRONG `146·S0·S2 + 137·S0·S4 + 77·S0·S6 + -37·S0·S8 + 3·S0·S10 + -166·S1·S2 + -98·S1·S4 + 28·S1·S6 + -2·S1·S8 + -36·S2·S2 + -197·S2·S3 + 49·S2·S4 + -196·S2·S5 + 233·S2·S6 + 14·S2·S7 + 1·S2·S8`
- case 47 scaled short3 budget 64: WRONG `146·S0·S2 + 137·S0·S4 + 77·S0·S6 + -37·S0·S8 + 3·S0·S10 + -166·S1·S2 + -98·S1·S4 + 28·S1·S6 + -2·S1·S8 + -36·S2·S2 + -197·S2·S3 + 49·S2·S4 + -196·S2·S5 + 233·S2·S6 + 14·S2·S7 + 1·S2·S8`
- case 48 scaled short3 budget 24: WRONG `36·S0·S1 + 23·S0·S3 + 26·S0·S5 + 27·S0·S7 + -507·S0·S9 + 36·S1·S1 + 23·S1·S3 + 14·S1·S5 + -1·S1·S7 + -252·S2·S2 + -209·S2·S4 + -98·S2·S6 + 7·S2·S8 + -98·S3·S3 + -355·S3·S5 + -2·S3·S7`
- case 48 scaled short3 budget 64: WRONG `36·S0·S1 + 23·S0·S3 + 26·S0·S5 + 27·S0·S7 + -507·S0·S9 + 36·S1·S1 + 23·S1·S3 + 14·S1·S5 + -1·S1·S7 + -252·S2·S2 + -209·S2·S4 + -98·S2·S6 + 7·S2·S8 + -98·S3·S3 + -355·S3·S5 + -2·S3·S7`
- case 49 outside short3 budget 24: WRONG `2·S1·S3 + 36·S2·S4 + -49·S4·S4 + 14·S4·S6`
- case 49 outside short3 budget 64: WRONG `2·S1·S3 + 36·S2·S4 + -49·S4·S4 + 14·S4·S6`
- case 50 outside short3 budget 16: WRONG `36·S1·S2 + 2·S1·S6 + -13·S2·S3 + -35·S2·S5 + 13·S2·S7`
- case 50 outside short3 budget 24: WRONG `36·S1·S2 + 2·S1·S6 + -13·S2·S3 + -35·S2·S5 + 13·S2·S7`
- case 50 outside short3 budget 64: WRONG `36·S1·S2 + 2·S1·S6 + -13·S2·S3 + -35·S2·S5 + 13·S2·S7`
- case 51 outside short3 budget 16: WRONG `36·S0·S4 + -13·S0·S6 + -35·S0·S8 + 13·S0·S10 + 3·S1·S1`
- case 51 outside short3 budget 24: WRONG `36·S0·S4 + -13·S0·S6 + -35·S0·S8 + 13·S0·S10 + 3·S1·S1`
- case 51 outside short3 budget 64: WRONG `36·S0·S4 + -13·S0·S6 + -35·S0·S8 + 13·S0·S10 + 3·S1·S1`
- case 52 outside short3 budget 16: WRONG `39·S1·S2 + -13·S2·S3 + -35·S2·S5 + 13·S2·S7`
- case 52 outside short3 budget 24: WRONG `39·S1·S2 + -13·S2·S3 + -35·S2·S5 + 13·S2·S7`
- case 52 outside short3 budget 64: WRONG `39·S1·S2 + -13·S2·S3 + -35·S2·S5 + 13·S2·S7`
- case 53 outside short3 budget 16: WRONG `36·S0·S4 + -13·S0·S6 + -35·S0·S8 + 13·S0·S10 + 1·S1·S2`
- case 53 outside short3 budget 24: WRONG `36·S0·S4 + -13·S0·S6 + -35·S0·S8 + 13·S0·S10 + 1·S1·S2`
- case 53 outside short3 budget 64: WRONG `36·S0·S4 + -13·S0·S6 + -35·S0·S8 + 13·S0·S10 + 1·S1·S2`
- case 54 outside short3 budget 16: WRONG `36·S1·S2 + -13·S1·S4 + 2·S1·S5 + -35·S1·S6 + 13·S1·S8`
- case 54 outside short3 budget 24: WRONG `36·S1·S2 + -13·S1·S4 + 2·S1·S5 + -35·S1·S6 + 13·S1·S8`
- case 54 outside short3 budget 64: WRONG `36·S1·S2 + -13·S1·S4 + 2·S1·S5 + -35·S1·S6 + 13·S1·S8`
- case 55 outside short3 budget 16: WRONG `38·S1·S2 + -13·S1·S4 + -35·S1·S6 + 13·S1·S8`
- case 55 outside short3 budget 24: WRONG `38·S1·S2 + -13·S1·S4 + -35·S1·S6 + 13·S1·S8`
- case 55 outside short3 budget 64: WRONG `38·S1·S2 + -13·S1·S4 + -35·S1·S6 + 13·S1·S8`
- case 56 outside short3 budget 16: WRONG `36·S1·S2 + 3·S1·S4 + -13·S2·S3 + 14·S2·S5 + -1·S2·S7 + -49·S3·S4 + 14·S3·S6`
- case 56 outside short3 budget 24: WRONG `36·S1·S2 + 3·S1·S4 + -13·S2·S3 + 14·S2·S5 + -1·S2·S7 + -49·S3·S4 + 14·S3·S6`
- case 56 outside short3 budget 64: WRONG `36·S1·S2 + 3·S1·S4 + -13·S2·S3 + 14·S2·S5 + -1·S2·S7 + -49·S3·S4 + 14·S3·S6`
- case 57 outside short3 budget 16: WRONG `36·S1·S2 + -13·S1·S4 + -33·S1·S6 + 13·S1·S8`
- case 57 outside short3 budget 24: WRONG `36·S1·S2 + -13·S1·S4 + -33·S1·S6 + 13·S1·S8`
- case 57 outside short3 budget 64: WRONG `36·S1·S2 + -13·S1·S4 + -33·S1·S6 + 13·S1·S8`
- case 58 outside short3 budget 24: WRONG `1·S1·S3 + 36·S1·S4 + -49·S3·S4 + 14·S4·S5`
- case 58 outside short3 budget 64: WRONG `1·S1·S3 + 36·S1·S4 + -49·S3·S4 + 14·S4·S5`
- case 59 outside short3 budget 16: WRONG `1·S1·S3 + 36·S1·S5 + -49·S3·S5 + 14·S5·S5`
- case 59 outside short3 budget 24: WRONG `1·S1·S3 + 36·S1·S5 + -49·S3·S5 + 14·S5·S5`
- case 59 outside short3 budget 64: WRONG `1·S1·S3 + 36·S1·S5 + -49·S3·S5 + 14·S5·S5`
- case 60 outside short3 budget 24: WRONG `1·S1·S2 + 36·S2·S3 + -49·S3·S4 + 14·S3·S6`
- case 60 outside short3 budget 64: WRONG `1·S1·S2 + 36·S2·S3 + -49·S3·S4 + 14·S3·S6`

## Median search time, microseconds, over all cases and budgets

| arm | median | max |
|---|---|---|
| cold | 26 | 4865 |
| bookA | 36 | 4879 |
| bookB | 19 | 4845 |
| short | 8223 | 54569 |
| short9 | 6088 | 25858 |
| short3 | 3132 | 10320 |

## Decision

1. short solves 48 held-out cases at 11 observations; best earlier arm cold solves 4: met
2. outside cases with an accepted short formula: 0: met
3. accepted short formulas failing expansion or Lean: 0: met
