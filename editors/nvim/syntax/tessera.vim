" Vim syntax file
" Language: Tessera (.tes programs and .spec contracts)

if exists("b:current_syntax")
  finish
endif

syntax case match
" Names may use any Unicode letter (μ, σ, …) but not ² or glyphs.
syntax iskeyword @,48-57,_,192-255

" Contracts: `requires …` / `ensures …` header lines.
syntax match tesContractKeyword /^\s*\%(requires\|ensures\)\>/ nextgroup=tesContractSubject skipwhite
syntax match tesContractSubject /\h\w*\%(\.\h\w*\)\?/ contained
syntax keyword tesContractName input result
syntax match tesContractName /\<positive-input\>/
syntax match tesPredicate /\<\%(non\%(decreasing\|increasing\|empty\)\|positive\|distinct-count\|positive-count\|ties-by-first-occurrence\|frequency-non\%(in\|de\)creasing\|\%(smallest\|largest\|most-frequent\|least-frequent\|permutation\|submultiset\|count\|sum\|product\|mean\|sum-of-squares\|population-variance\|pair-distance\)-of\)\>/

" Type signatures: `name : Vec Int n × … → …`
syntax match tesSignature /^\k\+\s\+:\s.*$/ contains=tesSignatureName,tesType,tesPipe,tesOperator,tesNumber,tesRecord,tesField
syntax match tesSignatureName /^\k\+/ contained
syntax keyword tesType Vec Matrix Array Int Real F32 F64 UInt8 Option contained

" Definitions and bindings.
syntax match tesDefinition /^\k\+\ze\s*\%((\s*\h\w*\%(\s*,\s*\h\w*\)*\s*)\)\?\s*←/
syntax match tesBinding /^\s\+\k\+\ze\s*←/
syntax match tesAssign /←/

" Records ⟨ field: … ∥ … ⟩
syntax match tesRecord /[⟨⟩∥]/
syntax match tesField /\<\k\+\ze:/

" Builtins.
syntax keyword tesBuiltin sum product length reverse positive sort frequencies take
syntax keyword tesBuiltin keysByCount selectRank lagDiff windowSum rowSum scanSum
syntax keyword tesBuiltin abs sign exp sqrt softmax layerNorm
syntax keyword tesBuiltin transpose swapAxes sumAxis reshape flatten
syntax keyword tesBuiltin grad attention getOr pair some none count
syntax keyword tesConstant asc desc upper lower first second

" einsum[ij,jk→ik]
syntax match tesBuiltin /\<einsum\ze\[/ nextgroup=tesSubscripts
syntax match tesSubscripts /\[[^\]]*\]/ contained contains=tesOperator

" Indexed reductions: ∑i,j …  and indexing xs[i]
syntax match tesReduce /∑/ nextgroup=tesIndexVars
syntax match tesIndexVars /\k\+\%(,\k\+\)*/ contained
syntax match tesIndex /\[\zs\k\+\ze\]/

" Compact glyph view.
syntax match tesGlyph /[∏↑⍖⍏⊕⧻]/

" Operators.
syntax match tesPipe /→/
syntax match tesOperator /[×÷*\/@+=²≥≤∈<>-]/

" Numbers: 3, 0.001, 1e-3
syntax match tesNumber /\<\d\+\%(\.\d\+\)\?\%([eE][+-]\?\d\+\)\?\>/

" Comments: `#` to end of line; `##` lines document the next definition.
" Defined last so they win over everything else on the line.
syntax match tesComment /#.*$/ contains=tesTodo
syntax match tesDocComment /^\s*##.*$/ contains=tesTodo
syntax keyword tesTodo TODO FIXME XXX NOTE contained

highlight default link tesContractKeyword Keyword
highlight default link tesContractSubject Identifier
highlight default link tesContractName Special
highlight default link tesPredicate Function
highlight default link tesSignatureName Function
highlight default link tesType Type
highlight default link tesDefinition Function
highlight default link tesBinding Identifier
highlight default link tesAssign Statement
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
highlight default link tesNumber Number
highlight default link tesComment Comment
highlight default link tesDocComment SpecialComment
highlight default link tesTodo Todo

let b:current_syntax = "tessera"
