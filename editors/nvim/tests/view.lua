-- From the repository root: PATH="$PWD/target/debug:$PATH" nvim --headless -u NONE -l editors/nvim/tests/view.lua
vim.opt.runtimepath:prepend(vim.fn.getcwd() .. "/editors/nvim")
vim.cmd("filetype plugin on")
local file = vim.fn.tempname() .. ".tes"
local lines = { "# Keep this comment", "𝑓(xs) ← xs → frequencies → keysByCount(desc) → take 3 → product" }
vim.fn.writefile(lines, file)
vim.cmd.edit(vim.fn.fnameescape(file))
local source = vim.api.nvim_get_current_buf()
assert(vim.wait(5000, function()
  local client = vim.lsp.get_clients({ name = "tessera", bufnr = source })[1]
  return client and client.initialized
end), "Tessera LSP did not attach")
local edited = lines[2]:gsub("take ", "take  ")
vim.api.nvim_buf_set_lines(source, 1, 2, false, { edited })
local tick = vim.api.nvim_buf_get_changedtick(source)
for _, view in ipairs({ "graph", "pipeline", "glyph" }) do
  vim.cmd("TesseraView " .. view)
  assert(vim.wait(5000, function()
    return vim.api.nvim_get_current_buf() ~= source
  end), "Tessera view did not open")
  local scratch = vim.api.nvim_get_current_buf()
  assert(vim.bo.readonly and not vim.bo.modifiable and not vim.bo.modified)
  local jump = vim.fn.search("3 distinct input keys")
  assert(jump > 0)
  local enter = vim.api.nvim_replace_termcodes("<CR>", true, false, true)
  vim.api.nvim_feedkeys(enter, "mx", false)
  assert(vim.api.nvim_get_current_buf() == source)
  assert(vim.deep_equal(vim.api.nvim_win_get_cursor(0), { 2, edited:find("take") - 1 }))
  vim.cmd("wincmd w")
  assert(vim.api.nvim_get_current_buf() == scratch)
  vim.api.nvim_feedkeys("q", "mx", false)
  assert(vim.api.nvim_get_current_buf() == source)
  assert(not vim.api.nvim_buf_is_valid(scratch))
end
assert(vim.api.nvim_buf_get_changedtick(source) == tick)
assert(vim.deep_equal(vim.api.nvim_buf_get_lines(source, 0, -1, false), { lines[1], edited }))
vim.ui.input = function(_, callback) callback("4") end
local approve = false
vim.ui.select = function(choices, _, callback)
  if approve then
    callback(choices[2])
  else
    callback(choices[1])
  end
end
for _, accept in ipairs({ false, true }) do
  approve = accept
  local reviewed = false
  vim.notify = function(message, _, opts)
    assert(opts and opts.title == "Tessera edit review", message)
    assert(message:find("Sharing preserved") and message:find("firstFailureChange"))
    reviewed = true
  end
  vim.cmd("TesseraView graph")
  assert(vim.wait(5000, function() return vim.api.nvim_get_current_buf() ~= source end))
  assert(vim.fn.search("take(3,") > 0)
  vim.api.nvim_feedkeys("e", "mx", false)
  assert(vim.wait(5000, function() return reviewed end))
  if accept then
    assert(vim.wait(5000, function() return vim.api.nvim_get_current_buf() == source end))
    assert(vim.api.nvim_buf_get_lines(source, 1, 2, false)[1] == edited:gsub("take  3", "take  4"))
  else
    vim.api.nvim_feedkeys("q", "mx", false)
    assert(vim.api.nvim_buf_get_changedtick(source) == tick)
  end
end
assert(vim.deep_equal(vim.fn.readfile(file), lines))
-- A new source version changes both the slot dictionary and the display.
vim.cmd("TesseraView graph")
assert(vim.wait(5000, function() return vim.api.nvim_get_current_buf() ~= source end))
assert(vim.fn.search("take(4,") > 0)
vim.api.nvim_feedkeys("q", "mx", false)
-- Evict the client's handle from another consumer of the same connection.
local client = vim.lsp.get_clients({ name = "tessera", bufnr = source })[1]
local other = client:request_sync("tessera/viewDelta", {
  uri = vim.uri_from_bufnr(source), version = vim.lsp.util.buf_versions[source], view = "glyph",
}, 2000, source)
assert(other and other.result.full.view == "glyph")
vim.cmd("TesseraView pipeline")
assert(vim.wait(5000, function() return vim.api.nvim_get_current_buf() ~= source end))
assert(vim.fn.search("4 distinct input keys") > 0)
vim.api.nvim_feedkeys("q", "mx", false)
vim.fn.delete(file)
