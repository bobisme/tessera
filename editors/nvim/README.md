# Tessera for Neovim

This plugin adds three things:

- Syntax highlighting for `.tes` programs and Tessera `.spec` contracts. It covers the package syntax from `notes/language` too: `pub`, `use … as`, hanging signatures, `spec` blocks, `type`, `if`/`match`, tests, strings with escapes and `f"{…}"` interpolation, `"""` blocks, runes, hex and underscored numbers, `↦`, `⇒`, `?` and holes (`← ?`). A `.spec` file counts as Tessera only when its first line starts with `requires` or `ensures`. Any other `.spec` file opens with the usual RPM `spec` filetype.
- Two-space indentation for Tessera buffers.
- The `tessera lsp` server for diagnostics, hover, code actions and formatting (`tessera fmt`). It reads plain, composite and typed array programs and `.spec` files. Files in the package syntax get lexical and documentation diagnostics only, until the module frontend lands. Hover shows the program's inferred signature, or a specification's verdict, plus the inferred type and documentation of the name under the cursor. Inlay hints show the inferred type of every parameter, local binding and helper, for example `μ: Real ←` or `ys: Vec Int[1..] positive(xs) ←`. Go to definition, references, highlighting and rename (`tessera rename`) work on definitions, parameters, local bindings and index variables. LazyVim formats on save through it. It starts only when a `tessera` executable is on `PATH`.

## Install

lazy.nvim:

```lua
{ dir = "~/src/tessera/editors/nvim", name = "tessera", lazy = false }
```

Without a plugin manager:

```lua
vim.opt.runtimepath:prepend(vim.fn.expand("~/src/tessera/editors/nvim"))
```
