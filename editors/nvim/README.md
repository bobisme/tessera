# Tessera for Neovim

This plugin adds three things:

- Syntax highlighting for `.tes` programs and Tessera `.spec` contracts. A `.spec` file counts as Tessera only when its first line starts with `requires` or `ensures`. Any other `.spec` file opens with the usual RPM `spec` filetype.
- Two-space indentation for Tessera buffers.
- The `tessera lsp` server for diagnostics, hover, code actions and formatting (`tessera fmt`). It reads plain, composite and typed array programs and `.spec` files. Hover shows the inferred type, or a specification's verdict, plus any documentation for the name under the cursor. Go to definition, references, highlighting and rename (`tessera rename`) work on definitions, parameters, local bindings and index variables. LazyVim formats on save through it. It starts only when a `tessera` executable is on `PATH`.

## Install

lazy.nvim:

```lua
{ dir = "~/src/tessera/editors/nvim", name = "tessera", lazy = false }
```

Without a plugin manager:

```lua
vim.opt.runtimepath:prepend(vim.fn.expand("~/src/tessera/editors/nvim"))
```
