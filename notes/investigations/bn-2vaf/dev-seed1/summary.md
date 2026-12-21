## Solved cases (expansion and Lean pass)

| family | arm | 6 | 11 | 16 | 24 | 64 |
|---|---|---|---|---|---|---|
| trees | cold | 0/12 | 2/12 | 2/12 | 4/12 | 12/12 |
| trees | bookA | 4/12 | 4/12 | 4/12 | 5/12 | 12/12 |
| trees | bookB | 0/12 | 2/12 | 2/12 | 4/12 | 12/12 |
| trees | short | 12/12 | 12/12 | 12/12 | 12/12 | 12/12 |
| trees | short9 | 12/12 | 12/12 | 12/12 | 12/12 | 12/12 |
| trees | short3 | 5/12 | 9/12 | 10/12 | 10/12 | 10/12 |
| powers | cold | 0/12 | 3/12 | 7/12 | 7/12 | 12/12 |
| powers | bookA | 0/12 | 3/12 | 7/12 | 7/12 | 12/12 |
| powers | bookB | 0/12 | 3/12 | 7/12 | 7/12 | 12/12 |
| powers | short | 11/12 | 12/12 | 12/12 | 12/12 | 12/12 |
| powers | short9 | 6/12 | 12/12 | 12/12 | 12/12 | 12/12 |
| powers | short3 | 4/12 | 4/12 | 10/12 | 11/12 | 11/12 |
| dense | cold | 0/12 | 0/12 | 0/12 | 0/12 | 12/12 |
| dense | bookA | 0/12 | 0/12 | 0/12 | 0/12 | 12/12 |
| dense | bookB | 0/12 | 0/12 | 0/12 | 0/12 | 12/12 |
| dense | short | 12/12 | 12/12 | 12/12 | 12/12 | 12/12 |
| dense | short9 | 12/12 | 12/12 | 12/12 | 12/12 | 12/12 |
| dense | short3 | 0/12 | 9/12 | 9/12 | 9/12 | 9/12 |
| scaled | cold | 0/12 | 0/12 | 0/12 | 0/12 | 12/12 |
| scaled | bookA | 0/12 | 0/12 | 0/12 | 0/12 | 12/12 |
| scaled | bookB | 0/12 | 0/12 | 0/12 | 0/12 | 12/12 |
| scaled | short | 2/12 | 12/12 | 12/12 | 12/12 | 12/12 |
| scaled | short9 | 0/12 | 1/12 | 12/12 | 12/12 | 12/12 |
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

- case 10 trees short3 budget 11: WRONG `-1·S0·S2 + 1·S1·S3 + -1·S1·S6 + 1·S1·S7 + -1·S2·S3 + 2·S2·S4 + 1·S2·S5 + -1·S2·S8 + 2·S3·S3 + 1·S3·S5 + -2·S3·S6 + 5·S4·S5 + 2·S4·S6 + 1·S5·S5`
- case 10 trees short3 budget 16: WRONG `-1·S0·S2 + 1·S1·S3 + -1·S1·S6 + 1·S1·S7 + -1·S2·S3 + 2·S2·S4 + 1·S2·S5 + -1·S2·S8 + 2·S3·S3 + 1·S3·S5 + -2·S3·S6 + 5·S4·S5 + 2·S4·S6 + 1·S5·S5`
- case 10 trees short3 budget 24: WRONG `-1·S0·S2 + 1·S1·S3 + -1·S1·S6 + 1·S1·S7 + -1·S2·S3 + 2·S2·S4 + 1·S2·S5 + -1·S2·S8 + 2·S3·S3 + 1·S3·S5 + -2·S3·S6 + 5·S4·S5 + 2·S4·S6 + 1·S5·S5`
- case 10 trees short3 budget 64: WRONG `-1·S0·S2 + 1·S1·S3 + -1·S1·S6 + 1·S1·S7 + -1·S2·S3 + 2·S2·S4 + 1·S2·S5 + -1·S2·S8 + 2·S3·S3 + 1·S3·S5 + -2·S3·S6 + 5·S4·S5 + 2·S4·S6 + 1·S5·S5`
- case 11 trees short3 budget 11: WRONG `1·S1·S4 + -1·S1·S5 + -1·S1·S6 + 1·S1·S7 + -1·S2·S3 + -3·S2·S5 + 1·S3·S3 + -2·S3·S4 + 1·S3·S5 + 1·S3·S6 + -1·S3·S7 + -3·S4·S4 + 2·S4·S5 + 2·S4·S6`
- case 11 trees short3 budget 16: WRONG `1·S1·S4 + -1·S1·S5 + -1·S1·S6 + 1·S1·S7 + -1·S2·S3 + -3·S2·S5 + 1·S3·S3 + -2·S3·S4 + 1·S3·S5 + 1·S3·S6 + -1·S3·S7 + -3·S4·S4 + 2·S4·S5 + 2·S4·S6`
- case 11 trees short3 budget 24: WRONG `1·S1·S4 + -1·S1·S5 + -1·S1·S6 + 1·S1·S7 + -1·S2·S3 + -3·S2·S5 + 1·S3·S3 + -2·S3·S4 + 1·S3·S5 + 1·S3·S6 + -1·S3·S7 + -3·S4·S4 + 2·S4·S5 + 2·S4·S6`
- case 11 trees short3 budget 64: WRONG `1·S1·S4 + -1·S1·S5 + -1·S1·S6 + 1·S1·S7 + -1·S2·S3 + -3·S2·S5 + 1·S3·S3 + -2·S3·S4 + 1·S3·S5 + 1·S3·S6 + -1·S3·S7 + -3·S4·S4 + 2·S4·S5 + 2·S4·S6`
- case 14 powers short3 budget 16: WRONG `2·S0·S6 + 2·S0·S8 + -36·S1·S3 + -12·S1·S5 + 16·S1·S7 + 30·S2·S4 + 56·S2·S6 + 29·S3·S3 + 98·S3·S5 + 1·S3·S7 + 70·S4·S4`
- case 14 powers short3 budget 24: WRONG `2·S0·S6 + 2·S0·S8 + -36·S1·S3 + -12·S1·S5 + 16·S1·S7 + 30·S2·S4 + 56·S2·S6 + 29·S3·S3 + 98·S3·S5 + 1·S3·S7 + 70·S4·S4`
- case 14 powers short3 budget 64: WRONG `2·S0·S6 + 2·S0·S8 + -36·S1·S3 + -12·S1·S5 + 16·S1·S7 + 30·S2·S4 + 56·S2·S6 + 29·S3·S3 + 98·S3·S5 + 1·S3·S7 + 70·S4·S4`
- case 26 dense short3 budget 11: WRONG `2·S0·S1 + 1·S0·S2 + -2·S0·S3 + 2·S0·S4 + 1·S0·S6 + 1·S0·S7 + 1·S0·S8 + 2·S0·S9 + -2·S0·S10 + -1·S1·S1 + -2·S1·S3 + -3·S1·S4 + 2·S1·S5 + 1·S1·S6 + -3·S1·S7 + 1·S1·S9 + -2·S2·S4 + 1·S2·S5 + -2·S2·S6 + -1·S2·S8 + 1·S3·S3 + -1·S3·S5 + 2·S3·S6 + -1·S4·S4 + -2·S4·S5 + -2·S5·S5`
- case 26 dense short3 budget 16: WRONG `2·S0·S1 + 1·S0·S2 + -2·S0·S3 + 2·S0·S4 + 1·S0·S6 + 1·S0·S7 + 1·S0·S8 + 2·S0·S9 + -2·S0·S10 + -1·S1·S1 + -2·S1·S3 + -3·S1·S4 + 2·S1·S5 + 1·S1·S6 + -3·S1·S7 + 1·S1·S9 + -2·S2·S4 + 1·S2·S5 + -2·S2·S6 + -1·S2·S8 + 1·S3·S3 + -1·S3·S5 + 2·S3·S6 + -1·S4·S4 + -2·S4·S5 + -2·S5·S5`
- case 26 dense short3 budget 24: WRONG `2·S0·S1 + 1·S0·S2 + -2·S0·S3 + 2·S0·S4 + 1·S0·S6 + 1·S0·S7 + 1·S0·S8 + 2·S0·S9 + -2·S0·S10 + -1·S1·S1 + -2·S1·S3 + -3·S1·S4 + 2·S1·S5 + 1·S1·S6 + -3·S1·S7 + 1·S1·S9 + -2·S2·S4 + 1·S2·S5 + -2·S2·S6 + -1·S2·S8 + 1·S3·S3 + -1·S3·S5 + 2·S3·S6 + -1·S4·S4 + -2·S4·S5 + -2·S5·S5`
- case 26 dense short3 budget 64: WRONG `2·S0·S1 + 1·S0·S2 + -2·S0·S3 + 2·S0·S4 + 1·S0·S6 + 1·S0·S7 + 1·S0·S8 + 2·S0·S9 + -2·S0·S10 + -1·S1·S1 + -2·S1·S3 + -3·S1·S4 + 2·S1·S5 + 1·S1·S6 + -3·S1·S7 + 1·S1·S9 + -2·S2·S4 + 1·S2·S5 + -2·S2·S6 + -1·S2·S8 + 1·S3·S3 + -1·S3·S5 + 2·S3·S6 + -1·S4·S4 + -2·S4·S5 + -2·S5·S5`
- case 30 dense short3 budget 11: WRONG `-2·S0·S1 + -2·S0·S2 + -1·S0·S3 + -1·S0·S6 + 1·S0·S7 + 2·S0·S8 + -2·S0·S9 + 1·S0·S10 + -1·S1·S1 + -1·S1·S2 + -1·S1·S3 + 1·S1·S5 + -1·S1·S6 + 1·S1·S9 + 2·S2·S2 + 1·S2·S3 + -2·S2·S4 + -2·S2·S5 + 1·S2·S6 + -1·S2·S7 + -1·S2·S8 + 3·S3·S4 + 1·S3·S5 + -1·S3·S7 + -2·S4·S4 + -3·S4·S5 + 2·S4·S6`
- case 30 dense short3 budget 16: WRONG `-2·S0·S1 + -2·S0·S2 + -1·S0·S3 + -1·S0·S6 + 1·S0·S7 + 2·S0·S8 + -2·S0·S9 + 1·S0·S10 + -1·S1·S1 + -1·S1·S2 + -1·S1·S3 + 1·S1·S5 + -1·S1·S6 + 1·S1·S9 + 2·S2·S2 + 1·S2·S3 + -2·S2·S4 + -2·S2·S5 + 1·S2·S6 + -1·S2·S7 + -1·S2·S8 + 3·S3·S4 + 1·S3·S5 + -1·S3·S7 + -2·S4·S4 + -3·S4·S5 + 2·S4·S6`
- case 30 dense short3 budget 24: WRONG `-2·S0·S1 + -2·S0·S2 + -1·S0·S3 + -1·S0·S6 + 1·S0·S7 + 2·S0·S8 + -2·S0·S9 + 1·S0·S10 + -1·S1·S1 + -1·S1·S2 + -1·S1·S3 + 1·S1·S5 + -1·S1·S6 + 1·S1·S9 + 2·S2·S2 + 1·S2·S3 + -2·S2·S4 + -2·S2·S5 + 1·S2·S6 + -1·S2·S7 + -1·S2·S8 + 3·S3·S4 + 1·S3·S5 + -1·S3·S7 + -2·S4·S4 + -3·S4·S5 + 2·S4·S6`
- case 30 dense short3 budget 64: WRONG `-2·S0·S1 + -2·S0·S2 + -1·S0·S3 + -1·S0·S6 + 1·S0·S7 + 2·S0·S8 + -2·S0·S9 + 1·S0·S10 + -1·S1·S1 + -1·S1·S2 + -1·S1·S3 + 1·S1·S5 + -1·S1·S6 + 1·S1·S9 + 2·S2·S2 + 1·S2·S3 + -2·S2·S4 + -2·S2·S5 + 1·S2·S6 + -1·S2·S7 + -1·S2·S8 + 3·S3·S4 + 1·S3·S5 + -1·S3·S7 + -2·S4·S4 + -3·S4·S5 + 2·S4·S6`
- case 35 dense short3 budget 11: WRONG `2·S0·S2 + 2·S0·S3 + 2·S0·S4 + 2·S0·S7 + -2·S0·S9 + -1·S0·S10 + -1·S1·S2 + -2·S1·S3 + -1·S1·S6 + 3·S1·S7 + -2·S1·S8 + 2·S1·S9 + -2·S2·S3 + -1·S2·S5 + -2·S2·S7 + -1·S2·S8 + -1·S3·S3 + 2·S3·S4 + 1·S3·S5 + 1·S3·S6 + 1·S3·S7 + 2·S4·S4 + -1·S4·S5 + -1·S4·S6 + -1·S5·S5`
- case 35 dense short3 budget 16: WRONG `2·S0·S2 + 2·S0·S3 + 2·S0·S4 + 2·S0·S7 + -2·S0·S9 + -1·S0·S10 + -1·S1·S2 + -2·S1·S3 + -1·S1·S6 + 3·S1·S7 + -2·S1·S8 + 2·S1·S9 + -2·S2·S3 + -1·S2·S5 + -2·S2·S7 + -1·S2·S8 + -1·S3·S3 + 2·S3·S4 + 1·S3·S5 + 1·S3·S6 + 1·S3·S7 + 2·S4·S4 + -1·S4·S5 + -1·S4·S6 + -1·S5·S5`
- case 35 dense short3 budget 24: WRONG `2·S0·S2 + 2·S0·S3 + 2·S0·S4 + 2·S0·S7 + -2·S0·S9 + -1·S0·S10 + -1·S1·S2 + -2·S1·S3 + -1·S1·S6 + 3·S1·S7 + -2·S1·S8 + 2·S1·S9 + -2·S2·S3 + -1·S2·S5 + -2·S2·S7 + -1·S2·S8 + -1·S3·S3 + 2·S3·S4 + 1·S3·S5 + 1·S3·S6 + 1·S3·S7 + 2·S4·S4 + -1·S4·S5 + -1·S4·S6 + -1·S5·S5`
- case 35 dense short3 budget 64: WRONG `2·S0·S2 + 2·S0·S3 + 2·S0·S4 + 2·S0·S7 + -2·S0·S9 + -1·S0·S10 + -1·S1·S2 + -2·S1·S3 + -1·S1·S6 + 3·S1·S7 + -2·S1·S8 + 2·S1·S9 + -2·S2·S3 + -1·S2·S5 + -2·S2·S7 + -1·S2·S8 + -1·S3·S3 + 2·S3·S4 + 1·S3·S5 + 1·S3·S6 + 1·S3·S7 + 2·S4·S4 + -1·S4·S5 + -1·S4·S6 + -1·S5·S5`
- case 37 scaled short3 budget 24: WRONG `71·S0·S2 + 62·S0·S4 + 21·S0·S6 + -12·S0·S8 + 1·S0·S10 + -36·S1·S1 + 36·S1·S2 + -23·S1·S3 + -49·S1·S4 + 84·S1·S5 + -268·S1·S6 + 333·S1·S7 + -1·S1·S8 + 2·S1·S9 + -813·S4·S5`
- case 37 scaled short3 budget 64: WRONG `71·S0·S2 + 62·S0·S4 + 21·S0·S6 + -12·S0·S8 + 1·S0·S10 + -36·S1·S1 + 36·S1·S2 + -23·S1·S3 + -49·S1·S4 + 84·S1·S5 + -268·S1·S6 + 333·S1·S7 + -1·S1·S8 + 2·S1·S9 + -813·S4·S5`
- case 38 scaled short3 budget 24: WRONG `-325·S0·S1 + -235·S0·S3 + -49·S0·S5 + 556·S0·S7 + -3·S0·S9 + -339·S2·S2 + -196·S2·S4 + 56·S2·S6 + -614·S2·S8`
- case 38 scaled short3 budget 64: WRONG `-325·S0·S1 + -235·S0·S3 + -49·S0·S5 + 556·S0·S7 + -3·S0·S9 + -339·S2·S2 + -196·S2·S4 + 56·S2·S6 + -614·S2·S8`
- case 39 scaled short3 budget 24: WRONG `198·S0·S1 + 108·S0·S2 + 116·S0·S3 + 105·S0·S4 + 3·S0·S5 + 76·S0·S6 + -316·S0·S7 + 95·S0·S8 + 24·S0·S9 + -7·S0·S10 + -82·S1·S1 + -88·S1·S3 + -42·S1·S5 + 24·S1·S7 + -2·S1·S9 + -49·S3·S3 + 14·S3·S5 + -1·S3·S7`
- case 39 scaled short3 budget 64: WRONG `198·S0·S1 + 108·S0·S2 + 116·S0·S3 + 105·S0·S4 + 3·S0·S5 + 76·S0·S6 + -316·S0·S7 + 95·S0·S8 + 24·S0·S9 + -7·S0·S10 + -82·S1·S1 + -88·S1·S3 + -42·S1·S5 + 24·S1·S7 + -2·S1·S9 + -49·S3·S3 + 14·S3·S5 + -1·S3·S7`
- case 40 scaled short3 budget 24: WRONG `437·S0·S1 + -181·S0·S2 + 362·S0·S3 + -150·S0·S4 + 245·S0·S5 + -112·S0·S6 + -112·S0·S7 + 50·S0·S8 + 9·S0·S9 + -4·S0·S10 + -108·S1·S1 + -105·S1·S3 + -42·S1·S5 + 3·S1·S7 + 395·S2·S7 + -114·S3·S3 + -98·S3·S5 + 7·S3·S7`
- case 40 scaled short3 budget 64: WRONG `437·S0·S1 + -181·S0·S2 + 362·S0·S3 + -150·S0·S4 + 245·S0·S5 + -112·S0·S6 + -112·S0·S7 + 50·S0·S8 + 9·S0·S9 + -4·S0·S10 + -108·S1·S1 + -105·S1·S3 + -42·S1·S5 + 3·S1·S7 + 395·S2·S7 + -114·S3·S3 + -98·S3·S5 + 7·S3·S7`
- case 41 scaled short3 budget 24: WRONG `-363·S1·S1 + -304·S1·S3 + -107·S1·S5 + 437·S1·S7 + -606·S1·S8 + 7·S1·S9 + -196·S3·S3 + 56·S3·S5 + -4·S3·S7`
- case 41 scaled short3 budget 64: WRONG `-363·S1·S1 + -304·S1·S3 + -107·S1·S5 + 437·S1·S7 + -606·S1·S8 + 7·S1·S9 + -196·S3·S3 + 56·S3·S5 + -4·S3·S7`
- case 42 scaled short3 budget 24: WRONG `-335·S0·S2 + -287·S0·S4 + -189·S0·S6 + 87·S0·S8 + -7·S0·S10 + -432·S1·S1 + -216·S1·S2 + -362·S1·S3 + -147·S1·S4 + -266·S1·S5 + 42·S1·S6 + 40·S1·S7 + -3·S1·S8 + -2·S1·S9 + -220·S2·S3 + -126·S2·S5 + 9·S2·S7 + -303·S3·S3 + -14·S3·S5 + 1·S3·S7`
- case 42 scaled short3 budget 64: WRONG `-335·S0·S2 + -287·S0·S4 + -189·S0·S6 + 87·S0·S8 + -7·S0·S10 + -432·S1·S1 + -216·S1·S2 + -362·S1·S3 + -147·S1·S4 + -266·S1·S5 + 42·S1·S6 + 40·S1·S7 + -3·S1·S8 + -2·S1·S9 + -220·S2·S3 + -126·S2·S5 + 9·S2·S7 + -303·S3·S3 + -14·S3·S5 + 1·S3·S7`
- case 43 scaled short3 budget 24: WRONG `418·S0·S1 + 375·S0·S3 + 280·S0·S5 + -125·S0·S7 + 10·S0·S9 + 298·S0·S10 + -106·S1·S1 + -333·S1·S2 + -114·S1·S3 + -196·S1·S4 + -63·S1·S5 + 56·S1·S6 + 36·S1·S7 + -4·S1·S8 + -3·S1·S9 + -245·S2·S3 + 70·S2·S5 + -5·S2·S7 + -98·S3·S3 + 28·S3·S5 + -2·S3·S7`
- case 43 scaled short3 budget 64: WRONG `418·S0·S1 + 375·S0·S3 + 280·S0·S5 + -125·S0·S7 + 10·S0·S9 + 298·S0·S10 + -106·S1·S1 + -333·S1·S2 + -114·S1·S3 + -196·S1·S4 + -63·S1·S5 + 56·S1·S6 + 36·S1·S7 + -4·S1·S8 + -3·S1·S9 + -245·S2·S3 + 70·S2·S5 + -5·S2·S7 + -98·S3·S3 + 28·S3·S5 + -2·S3·S7`
- case 44 scaled short3 budget 24: WRONG `115·S0·S2 + 137·S0·S4 + 77·S0·S6 + -37·S0·S8 + 3·S0·S10 + -36·S1·S1 + -59·S1·S3 + -14·S1·S5 + 1·S1·S7 + -65·S3·S3 + -42·S3·S5 + 504·S3·S6 + 3·S3·S7 + 531·S4·S5`
- case 44 scaled short3 budget 64: WRONG `115·S0·S2 + 137·S0·S4 + 77·S0·S6 + -37·S0·S8 + 3·S0·S10 + -36·S1·S1 + -59·S1·S3 + -14·S1·S5 + 1·S1·S7 + -65·S3·S3 + -42·S3·S5 + 504·S3·S6 + 3·S3·S7 + 531·S4·S5`
- case 45 scaled short3 budget 24: WRONG `72·S0·S1 + 10·S0·S3 + -119·S0·S5 + -559·S0·S7 + -3·S0·S9 + -72·S1·S1 + -100·S1·S3 + -28·S1·S5 + 2·S1·S7 + -972·S1·S9 + -49·S3·S3 + 14·S3·S5 + -1·S3·S7 + -285·S4·S5`
- case 45 scaled short3 budget 64: WRONG `72·S0·S1 + 10·S0·S3 + -119·S0·S5 + -559·S0·S7 + -3·S0·S9 + -72·S1·S1 + -100·S1·S3 + -28·S1·S5 + 2·S1·S7 + -972·S1·S9 + -49·S3·S3 + 14·S3·S5 + -1·S3·S7 + -285·S4·S5`
- case 46 scaled short3 budget 24: WRONG `762·S0·S10 + 261·S1·S1 + 199·S1·S3 + 147·S1·S5 + -63·S1·S7 + 5·S1·S9 + -49·S3·S3 + -743·S3·S5 + -1·S3·S7 + -928·S4·S6`
- case 46 scaled short3 budget 64: WRONG `762·S0·S10 + 261·S1·S1 + 199·S1·S3 + 147·S1·S5 + -63·S1·S7 + 5·S1·S9 + -49·S3·S3 + -743·S3·S5 + -1·S3·S7 + -928·S4·S6`
- case 47 scaled short3 budget 24: WRONG `-288·S0·S2 + -260·S0·S4 + -161·S0·S6 + 22·S0·S8 + -1·S0·S10 + 125·S1·S1 + 144·S1·S2 + 114·S1·S3 + 163·S1·S4 + 63·S1·S5 + 84·S1·S6 + -36·S1·S7 + -6·S1·S8 + 3·S1·S9 + 98·S2·S3 + -28·S2·S5 + 2·S2·S7 + 98·S3·S3 + -28·S3·S5 + 2·S3·S7 + -918·S4·S5`
- case 47 scaled short3 budget 64: WRONG `-288·S0·S2 + -260·S0·S4 + -161·S0·S6 + 22·S0·S8 + -1·S0·S10 + 125·S1·S1 + 144·S1·S2 + 114·S1·S3 + 163·S1·S4 + 63·S1·S5 + 84·S1·S6 + -36·S1·S7 + -6·S1·S8 + 3·S1·S9 + 98·S2·S3 + -28·S2·S5 + 2·S2·S7 + 98·S3·S3 + -28·S3·S5 + 2·S3·S7 + -918·S4·S5`
- case 48 scaled short3 budget 24: WRONG `-36·S0·S2 + -59·S0·S4 + -217·S0·S6 + -494·S0·S8 + 3·S0·S10 + -136·S1·S1 + -114·S1·S3 + -63·S1·S5 + 36·S1·S7 + -3·S1·S9 + -432·S2·S2 + -358·S2·S4 + -168·S2·S6 + 12·S2·S8 + -98·S3·S3 + 28·S3·S5 + -2·S3·S7`
- case 48 scaled short3 budget 64: WRONG `-36·S0·S2 + -59·S0·S4 + -217·S0·S6 + -494·S0·S8 + 3·S0·S10 + -136·S1·S1 + -114·S1·S3 + -63·S1·S5 + 36·S1·S7 + -3·S1·S9 + -432·S2·S2 + -358·S2·S4 + -168·S2·S6 + 12·S2·S8 + -98·S3·S3 + 28·S3·S5 + -2·S3·S7`
- case 49 outside short3 budget 24: WRONG `3·S1·S4 + 16·S1·S5 + 12·S1·S6 + -4·S1·S7 + -1·S1·S8 + 33·S2·S3 + 6·S2·S5 + -3·S2·S7 + -16·S3·S3 + -65·S3·S4 + 4·S3·S5 + 5·S3·S6 + 1·S3·S7 + 13·S4·S5 + -1·S5·S5`
- case 49 outside short3 budget 64: WRONG `3·S1·S4 + 16·S1·S5 + 12·S1·S6 + -4·S1·S7 + -1·S1·S8 + 33·S2·S3 + 6·S2·S5 + -3·S2·S7 + -16·S3·S3 + -65·S3·S4 + 4·S3·S5 + 5·S3·S6 + 1·S3·S7 + 13·S4·S5 + -1·S5·S5`
- case 50 outside short3 budget 24: WRONG `2·S1·S2 + 36·S2·S3 + -49·S3·S4 + 14·S3·S6`
- case 50 outside short3 budget 64: WRONG `2·S1·S2 + 36·S2·S3 + -49·S3·S4 + 14·S3·S6`
- case 51 outside short3 budget 24: WRONG `1·S1·S1 + 36·S2·S4 + -49·S4·S4 + 14·S4·S6`
- case 51 outside short3 budget 64: WRONG `1·S1·S1 + 36·S2·S4 + -49·S4·S4 + 14·S4·S6`
- case 52 outside short3 budget 16: WRONG `2·S1·S1 + 36·S2·S2 + -13·S2·S4 + -35·S2·S6 + 13·S2·S8`
- case 52 outside short3 budget 24: WRONG `2·S1·S1 + 36·S2·S2 + -13·S2·S4 + -35·S2·S6 + 13·S2·S8`
- case 52 outside short3 budget 64: WRONG `2·S1·S1 + 36·S2·S2 + -13·S2·S4 + -35·S2·S6 + 13·S2·S8`
- case 53 outside short3 budget 16: WRONG `3·S1·S3 + 36·S1·S5 + -49·S3·S5 + 14·S5·S5`
- case 53 outside short3 budget 24: WRONG `3·S1·S3 + 36·S1·S5 + -49·S3·S5 + 14·S5·S5`
- case 53 outside short3 budget 64: WRONG `3·S1·S3 + 36·S1·S5 + -49·S3·S5 + 14·S5·S5`
- case 54 outside short3 budget 16: WRONG `36·S0·S4 + -13·S0·S6 + -35·S0·S8 + 13·S0·S10 + 3·S1·S4`
- case 54 outside short3 budget 24: WRONG `36·S0·S4 + -13·S0·S6 + -35·S0·S8 + 13·S0·S10 + 3·S1·S4`
- case 54 outside short3 budget 64: WRONG `36·S0·S4 + -13·S0·S6 + -35·S0·S8 + 13·S0·S10 + 3·S1·S4`
- case 55 outside short3 budget 24: WRONG `36·S1·S4 + 2·S1·S6 + -49·S3·S4 + 14·S4·S5`
- case 55 outside short3 budget 64: WRONG `36·S1·S4 + 2·S1·S6 + -49·S3·S4 + 14·S4·S5`
- case 56 outside short3 budget 16: WRONG `36·S0·S3 + -13·S0·S5 + -35·S0·S7 + 13·S0·S9 + 1·S1·S5`
- case 56 outside short3 budget 24: WRONG `36·S0·S3 + -13·S0·S5 + -35·S0·S7 + 13·S0·S9 + 1·S1·S5`
- case 56 outside short3 budget 64: WRONG `36·S0·S3 + -13·S0·S5 + -35·S0·S7 + 13·S0·S9 + 1·S1·S5`
- case 57 outside short3 budget 24: WRONG `3·S1·S4 + 16·S1·S5 + 12·S1·S6 + -4·S1·S7 + -1·S1·S8 + 33·S2·S3 + 6·S2·S5 + -3·S2·S7 + -16·S3·S3 + -65·S3·S4 + 4·S3·S5 + 5·S3·S6 + 1·S3·S7 + 13·S4·S5 + -1·S5·S5`
- case 57 outside short3 budget 64: WRONG `3·S1·S4 + 16·S1·S5 + 12·S1·S6 + -4·S1·S7 + -1·S1·S8 + 33·S2·S3 + 6·S2·S5 + -3·S2·S7 + -16·S3·S3 + -65·S3·S4 + 4·S3·S5 + 5·S3·S6 + 1·S3·S7 + 13·S4·S5 + -1·S5·S5`
- case 58 outside short3 budget 16: WRONG `36·S1·S2 + 2·S1·S6 + -13·S2·S3 + 14·S2·S5 + -1·S2·S7 + -49·S3·S4 + 14·S3·S6`
- case 58 outside short3 budget 24: WRONG `36·S1·S2 + 2·S1·S6 + -13·S2·S3 + 14·S2·S5 + -1·S2·S7 + -49·S3·S4 + 14·S3·S6`
- case 58 outside short3 budget 64: WRONG `36·S1·S2 + 2·S1·S6 + -13·S2·S3 + 14·S2·S5 + -1·S2·S7 + -49·S3·S4 + 14·S3·S6`
- case 59 outside short3 budget 16: WRONG `2·S1·S1 + 36·S2·S2 + -13·S2·S4 + -35·S2·S6 + 13·S2·S8`
- case 59 outside short3 budget 24: WRONG `2·S1·S1 + 36·S2·S2 + -13·S2·S4 + -35·S2·S6 + 13·S2·S8`
- case 59 outside short3 budget 64: WRONG `2·S1·S1 + 36·S2·S2 + -13·S2·S4 + -35·S2·S6 + 13·S2·S8`
- case 60 outside short3 budget 16: WRONG `36·S1·S2 + 2·S1·S5 + -13·S2·S3 + 14·S2·S5 + -1·S2·S7 + -49·S3·S4 + 14·S3·S6`
- case 60 outside short3 budget 24: WRONG `36·S1·S2 + 2·S1·S5 + -13·S2·S3 + 14·S2·S5 + -1·S2·S7 + -49·S3·S4 + 14·S3·S6`
- case 60 outside short3 budget 64: WRONG `36·S1·S2 + 2·S1·S5 + -13·S2·S3 + 14·S2·S5 + -1·S2·S7 + -49·S3·S4 + 14·S3·S6`

## Median search time, microseconds, over all cases and budgets

| arm | median | max |
|---|---|---|
| cold | 24 | 8069 |
| bookA | 40 | 8094 |
| bookB | 18 | 8076 |
| short | 4792 | 52781 |
| short9 | 4902 | 25113 |
| short3 | 2933 | 13211 |

## Decision

1. short solves 48 held-out cases at 11 observations; best earlier arm bookA solves 7: met
2. outside cases with an accepted short formula: 0: met
3. accepted short formulas failing expansion or Lean: 0: met
