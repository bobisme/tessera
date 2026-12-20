-- From the repository root: PATH="$PWD/target/debug:$PATH" nvim --headless -u NONE -l editors/nvim/tests/std.lua
vim.opt.runtimepath:prepend(vim.fn.getcwd() .. "/editors/nvim")
vim.cmd("filetype plugin on")
local file = vim.fn.tempname() .. ".tes"
vim.fn.writefile({ "use std.array (sum as total)", "main(xs) ← total xs" }, file)
vim.cmd.edit(vim.fn.fnameescape(file))
assert(vim.wait(5000, function()
  local client = vim.lsp.get_clients({ name = "tessera", bufnr = 0 })[1]
  return client and client.initialized
end), "Tessera LSP did not attach")
vim.api.nvim_win_set_cursor(0, { 2, #"main(xs) ← " })
vim.lsp.buf.definition()
assert(vim.wait(5000, function()
  return vim.api.nvim_buf_get_name(0):match("^tessera%-std:") ~= nil
end), "Definition did not open")
assert(vim.api.nvim_get_current_line():match("pub total"), vim.api.nvim_get_current_line())
assert(vim.bo.readonly and not vim.bo.modifiable and not vim.bo.modified)
assert(vim.bo.filetype == "tessera")
assert(#vim.lsp.get_clients({ bufnr = 0 }) == 0)
vim.fn.delete(file)
