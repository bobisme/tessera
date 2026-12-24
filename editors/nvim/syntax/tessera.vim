" Vim syntax file
" Language: Tessera (.tes modules, programs and contracts)
" Follows the lexical design in notes/language/foundations.md.

if exists("b:current_syntax")
  finish
endif

syntax case match
" Names may use any Unicode letter (μ, σ, …) but not ² or glyphs.
syntax iskeyword @,48-57,_,192-255

" Declarations and modules.
syntax keyword tesKeyword pub type spec effects test property bench
syntax keyword tesInclude use as
syntax keyword tesNamespace self super package std
syntax keyword tesConditional if then else match
syntax keyword tesRepeat for in
syntax keyword tesWordOperator and or not
syntax keyword tesAssert assert expectFailure
syntax keyword tesBoolean true false
syntax match tesKeyword /\<opaque\ze\s\+type\>/
syntax match tesKeyword /^\s\+\zscodec\ze\s\+\d/
syntax match tesKeyword /^\s\+\zsnoSuspend\ze\s*\%(#.*\)\?$/

" Simulation scenarios: `sim "title"`, then `setup`, `fault`, `run` and
" `expect` sections. Words like `next` and `seed` are keywords only in
" these positions; elsewhere they are ordinary names (`next ← …`).
syntax match tesKeyword /^sim\ze\s\+r\?"/
syntax match tesNamespace /\<sim\ze\./
syntax match tesScenario /^\s\+\zs\%(setup\|fault\|run\|expect\)\ze\%(\s\+r\?"[^"]*"\)\?\s*\%(#.*\)\?$/
syntax match tesScenario /^\s\+\zsseed\ze\s\+\d/
syntax match tesScenario /^\s\+\zs\%(optional\s\+\)\?\%(task\s\+\d\+\s\+\)\?\%(next\|at\s\+\d\+\)\ze\s\+\k\+(/ contains=tesNumber
syntax match tesScenario /^\s\+\zs\%(always\|after\)\ze\s\+\k\+[.(]/
syntax match tesScenario /)\s*\zs\%(fails\|with\)\>/
syntax match tesScenario /\s\zsis\ze\s\+\u/

" Contracts: `requires …` / `ensures …` in a spec block.
syntax match tesContractKeyword /^\s*\%(requires\|ensures\)\>/ nextgroup=tesContractSubject skipwhite
syntax match tesContractSubject /\k\+\%(\.\k\+\)\?/ contained contains=tesContractName
syntax keyword tesContractName input result
syntax match tesContractName /\<positive-input\>/
syntax match tesPredicate /\<\%(non\%(decreasing\|increasing\|empty\)\|distinct-count\|positive-count\|ties-by-first-occurrence\|frequency-non\%(in\|de\)creasing\|\%(smallest\|largest\|most-frequent\|least-frequent\|permutation\|submultiset\|count\|sum\|product\|mean\|sum-of-squares\|population-variance\|pair-distance\)-of\)\>/

" Types: builtin names, then any capitalized name (types and constructors).
syntax match tesTypeName /\<\u\k*\>/
syntax keyword tesType Vec Matrix Array Seq Map Set Int I64 U8 F64 F32 Bool Unit Rune String Bytes Option Result Stream Key Path Instant Timestamp Duration Secret
syntax keyword tesConstructor Some None Ok Err Continue Stop

" Definitions: a top-level name, optionally after `pub`, in either the
" one-line form `f(xs) ← …` or the module form with a hanging header.
syntax match tesDefinition /\%(^\|^pub\s\+\)\@<=\k\+\ze\s*\%((\|:\|←\|$\)/
syntax match tesBinding /^\s\+\k\+\ze\s*←/
" With a type: `x : Int ← 1` and `f(x: Int) → Int ← x`.
syntax match tesBinding /^\s\+\k\+\ze\s*:[^←↦]\+←/
syntax match tesBinding /^\s\+\k\+\ze([^←↦]*)\s*→[^←↦]\+←/
syntax match tesAssign /←/
" `← ?` is a hole: the implementation is missing on purpose.
syntax match tesHole /\%(←\s*\)\@<=?\ze\s*\%(#.*\)\?$/
syntax match tesLambda /↦/

" Records ⟨ field: … ∥ … ⟩
syntax match tesRecord /[⟨⟩∥]/
syntax match tesField /\<\k\+\ze:/

" Builtins.
syntax keyword tesBuiltin sum product length reverse positive sort frequencies take
syntax keyword tesBuiltin keysByCount selectRank lagDiff windowSum rowSum scanSum
syntax keyword tesBuiltin abs sign exp sqrt softmax layerNorm causalSoftmax crossEntropy embedding
syntax keyword tesBuiltin transpose swapAxes sumAxis reshape flatten
syntax keyword tesBuiltin grad attention getOr pair some none count
syntax keyword tesBuiltin map fold scan tryFold foldWhile iterate where equalEach mapErr
syntax keyword tesConstant asc desc upper lower

" einsum[ij,jk→ik]
syntax match tesBuiltin /\<einsum\ze\[/ nextgroup=tesSubscripts
syntax match tesSubscripts /\[[^\]]*\]/ contained contains=tesOperator

" Indexed reductions: ∑i,j …  and indexing xs[i]
syntax match tesReduce /∑/ nextgroup=tesIndexVars
syntax match tesIndexVars /\k\+\%(,\k\+\)*/ contained
syntax match tesIndex /\[\zs\k\+\ze\]/

" Compact glyph view.
syntax match tesGlyph /[∏↑⍖⍏⊕⧻]/

" Operators. `?` after an expression propagates an Err.
syntax match tesPipe /→/
syntax match tesOperator /[×÷*\/@+=≠²≥≤∈<>|-]/
syntax match tesOperator /\.\.[<=]\?/
syntax match tesOperator /⇒/
syntax match tesPropagate /\k\@<=?\|)\@<=?/

" Numbers: 3, 1_000, 0x2a, 0.001, 1.5e-3
syntax match tesNumber /\<0[xX]\x\+\%(_\x\+\)*\>/
syntax match tesNumber /\<\d\+\%(_\d\+\)*\%(\.\d\+\%(_\d\+\)*\)\?\%([eE][+-]\?\d\+\%(_\d\+\)*\)\?\>/

" Text. Strings and runes are defined after operators and numbers so a
" quote wins; `#` inside them is content, not a comment.
syntax match tesEscape /\\\%([\\"'nrt]\|u{\x\{1,6}}\)/ contained
syntax match tesBadEscape /\\[^\\"'nrtu]/ contained
syntax region tesString start=/"/ skip=/\\\\\|\\"/ end=/"\|$/ oneline contains=tesEscape,tesBadEscape
" r"…" has no escapes: a backslash is an ordinary character.
syntax match tesString /\<r"[^"]*\%("\|$\)/
syntax region tesFString matchgroup=tesString start=/\<f"/ skip=/\\\\\|\\"/ end=/"\|$/ oneline contains=tesEscape,tesBadEscape,tesInterpolation
syntax region tesInterpolation start=/{/ end=/}/ contained oneline contains=tesString,tesFString,tesRune
syntax match tesEscapedBrace /{{\|}}/ contained containedin=tesFString
syntax region tesTextBlock start=/"""\s*$/ end=/^\s*"""/ contains=tesEscape,tesBadEscape
syntax match tesRune /'\%([^\\']\|\\\%([\\"'nrt]\|u{\x\{1,6}}\)\)'/

" Comments: `#` to end of line; `##` in column one documents the next
" declaration. Defined last so they win over operators on the same line.
syntax match tesComment /#.*$/ contains=tesTodo
syntax match tesDocComment /^##.*$/ contains=tesTodo
syntax keyword tesTodo TODO FIXME XXX NOTE contained

highlight default link tesKeyword Keyword
highlight default link tesInclude Include
highlight default link tesNamespace Special
highlight default link tesConditional Conditional
highlight default link tesRepeat Repeat
highlight default link tesWordOperator Operator
highlight default link tesAssert Keyword
highlight default link tesScenario Keyword
highlight default link tesBoolean Boolean
highlight default link tesContractKeyword Keyword
highlight default link tesContractSubject Identifier
highlight default link tesContractName Special
highlight default link tesPredicate Function
highlight default link tesTypeName Type
highlight default link tesType Type
highlight default link tesConstructor Constant
highlight default link tesDefinition Function
highlight default link tesBinding Identifier
highlight default link tesAssign Statement
highlight default link tesHole Todo
highlight default link tesLambda Operator
highlight default link tesRecord Delimiter
highlight default link tesField Label
highlight default link tesBuiltin Function
highlight default link tesConstant Constant
highlight default link tesSubscripts String
highlight default link tesReduce Special
highlight default link tesIndexVars Special
highlight default link tesIndex Special
highlight default link tesGlyph Special
highlight default link tesPipe Operator
highlight default link tesOperator Operator
highlight default link tesPropagate Exception
highlight default link tesNumber Number
highlight default link tesString String
highlight default link tesFString String
highlight default link tesTextBlock String
highlight default link tesRune Character
highlight default link tesEscape SpecialChar
highlight default link tesBadEscape Error
highlight default link tesInterpolation Special
highlight default link tesComment Comment
highlight default link tesDocComment SpecialComment
highlight default link tesTodo Todo

let b:current_syntax = "tessera"
