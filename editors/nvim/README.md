# Tessera for Neovim

This plugin adds three things:

- Syntax highlighting for `.tes` programs and contracts. It covers the package syntax from `notes/language` too: `pub`, `use … as`, hanging signatures, `spec` blocks, `type`, `if`/`match`, tests, strings with escapes and `f"{…}"` interpolation, `"""` blocks, runes, hex and underscored numbers, `↦`, `⇒`, `?` and holes (`← ?`).
- Two-space indentation for Tessera buffers.
- The `tessera lsp` server for diagnostics, hover, code actions and formatting (`tessera fmt`). It starts when `tessera` is on `PATH`. Hover shows signatures, documentation and specification verdicts. Inlay hints show inferred types. References, highlighting and rename work on local names.

Go to definition follows imports and re-exports, including unsaved edits to
existing files. For `use std.array (sum as total)`, jump from `total` to open
the bundled Tessera implementation in a read-only buffer. The plugin asks
the running server for the `tessera-std:` source. No checkout is required.

Select `result.field` in a contract and run `:'<,'>TesseraDetermine` to
check whether legal results agree on that field. To try a specific input
and expression, place your cursor in the definition and run, for example:

```vim
:TesseraDetermine {"selection":"product result.rare","input":[5,5,2,2,3,3,1,7]}
```

The command shows the verdict, evidence scope and any witnesses from the
current buffer.

## Install

lazy.nvim:

```lua
{ dir = "~/src/tessera/editors/nvim", name = "tessera", lazy = false }
```

Without a plugin manager:

```lua
vim.opt.runtimepath:prepend(vim.fn.expand("~/src/tessera/editors/nvim"))
```
