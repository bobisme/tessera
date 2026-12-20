vim.bo.expandtab = true
vim.bo.shiftwidth = 2
vim.bo.softtabstop = 2
vim.bo.commentstring = "# %s"
vim.bo.comments = ":##,:#"

-- Embedded sources are immutable and have no filesystem path or overlay.
if vim.api.nvim_buf_get_name(0):match("^tessera%-std:") then
  return
end

vim.api.nvim_create_autocmd("BufReadCmd", {
  group = vim.api.nvim_create_augroup("TesseraStd", { clear = true }),
  pattern = "tessera-std:/*",
  callback = function(ev)
    local uri = vim.api.nvim_buf_get_name(ev.buf)
    for _, client in ipairs(vim.lsp.get_clients({ name = "tessera" })) do
      local reply = client:request_sync("tessera/stdSource", { uri = uri }, 2000, ev.buf)
      if reply and type(reply.result) == "string" then
        local lines = vim.split(reply.result:gsub("\n$", ""), "\n", { plain = true })
        local opts = vim.bo[ev.buf]
        opts.buftype = "nofile"
        opts.modifiable = true
        vim.api.nvim_buf_set_lines(ev.buf, 0, -1, false, lines)
        opts.modified = false
        opts.modifiable = false
        opts.readonly = true
        opts.filetype = "tessera"
        return
      end
    end
    error("No active Tessera server supplied " .. uri)
  end,
})

-- Attach the Tessera language server (diagnostics, hover, code actions) when available.
if vim.fn.executable("tessera") == 1 then
  vim.lsp.start({
    name = "tessera",
    cmd = { "tessera", "lsp" },
    root_dir = vim.fs.root(0, { "tessera.toml", "Cargo.toml", ".git" }) or vim.fn.getcwd(),
  })
end
