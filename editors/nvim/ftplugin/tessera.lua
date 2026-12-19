vim.bo.expandtab = true
vim.bo.shiftwidth = 2
vim.bo.softtabstop = 2
vim.bo.commentstring = "# %s"
vim.bo.comments = ":##,:#"

-- Attach the Tessera language server (diagnostics, hover, code actions) when available.
if vim.fn.executable("tessera") == 1 then
  vim.lsp.start({
    name = "tessera",
    cmd = { "tessera", "lsp" },
    root_dir = vim.fs.root(0, { "Cargo.toml", ".git" }) or vim.fn.getcwd(),
  })
end
