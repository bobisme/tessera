# Tessera for bat and Sublime Text

`Tessera.sublime-syntax` highlights `.tes` files. It follows the lexical design in
`notes/language/foundations.md` and matches the [Neovim syntax](../nvim/syntax/tessera.vim):

- comments, and `##` documentation in column one;
- strings with escapes, raw strings `r"…"`, `f"…{expr}…"` interpolation, `"""` blocks and runes. A `#` inside a literal is not a comment;
- decimal, hexadecimal and underscored numbers;
- `pub`, `use … as`, `type`, `spec`, `effects`, `test`, `property`, `bench`, `if`/`then`/`else`, `match`, `and`/`or`/`not`;
- definition names, local bindings, record field keys, `requires`/`ensures` contracts and `← ?` holes;
- builtin types, constructors, builtin functions and the operators `← → ↦ ⇒ ∑ ⟨ ∥ ⟩`, plus the glyphs.

It is lexical only. For highlighting that resolves names, use the `tessera lsp` semantic tokens in an editor.

## bat

```sh
mkdir -p "$(bat --config-dir)/syntaxes"
ln -sf "$PWD/editors/sublime/Tessera.sublime-syntax" "$(bat --config-dir)/syntaxes/"
bat cache --build
bat examples/stats.tes
```

Run these from the repository root. With the symlink, rerun `bat cache --build` after the syntax changes. Check the install with `bat --list-languages | grep Tessera`. `delta` reads the same cache, so `.tes` diffs are highlighted too.

## Sublime Text

Copy or symlink `Tessera.sublime-syntax` into your `Packages/User` directory.
