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

vim.api.nvim_buf_create_user_command(0, "TesseraDetermine", function(command)
  local buf = vim.api.nvim_get_current_buf()
  local client = vim.lsp.get_clients({ bufnr = buf, name = "tessera" })[1]
  if not client then
    vim.notify("No active Tessera language server", vim.log.levels.ERROR)
    return
  end
  local options = {}
  if command.args ~= "" then
    local ok, decoded = pcall(vim.json.decode, command.args)
    if not ok or type(decoded) ~= "table" or vim.islist(decoded) then
      vim.notify("Expected a JSON object with optional input and selection", vim.log.levels.ERROR)
      return
    end
    options = decoded
  end
  local params
  if command.range == 0 then
    if not options.selection then
      vim.notify("Select text or supply a selection expression", vim.log.levels.ERROR)
      return
    end
    params = vim.lsp.util.make_position_params(0, client.offset_encoding)
    params.range = { start = params.position, ["end"] = params.position }
    params.position = nil
  else
    params = vim.lsp.util.make_given_range_params(nil, nil, buf, client.offset_encoding)
  end
  params.selection = options.selection
  params.input = options.input
  params.textDocument.version = vim.lsp.util.buf_versions[buf]
  local tick = vim.api.nvim_buf_get_changedtick(buf)
  client:request("tessera/determine", params, function(err, report)
    if err then
      vim.notify(err.message, vim.log.levels.ERROR)
    elseif vim.api.nvim_buf_is_valid(buf) and vim.api.nvim_buf_get_changedtick(buf) == tick then
      local claim = report.determination
      local message = ("%s (%s): %s"):format(claim.status, claim.scope, claim.reason)
      if claim.witness then
        message = message .. "\n" .. vim.inspect(claim.witness)
      end
      vim.notify(message, vim.log.levels.INFO, { title = report.selected_expression })
    end
  end, buf)
end, { nargs = "?", range = true, desc = "Check determination of a contract result selection" })

-- Native test lenses: refresh on open and after edits; show the case on run.
vim.lsp.commands["tessera.showTest"] = function(command, ctx)
  local client = vim.lsp.get_client_by_id(ctx.client_id)
  if not client then
    return
  end
  client:request("workspace/executeCommand", command, function(err, reply)
    if err then
      vim.notify(err.message, vim.log.levels.ERROR)
    else
      vim.notify(reply.message .. "\n" .. vim.inspect(reply.case), vim.log.levels.INFO)
    end
  end, ctx.bufnr)
end
local lens_buf = vim.api.nvim_get_current_buf()
if vim.lsp.codelens.enable then
  -- Neovim 0.12+ refreshes enabled lenses itself.
  vim.lsp.codelens.enable(true, { bufnr = lens_buf })
else
  vim.api.nvim_create_autocmd({ "LspAttach", "BufEnter", "InsertLeave", "BufWritePost" }, {
    group = vim.api.nvim_create_augroup("TesseraLens" .. lens_buf, { clear = true }),
    buffer = lens_buf,
    callback = function()
      local client = vim.lsp.get_clients({ bufnr = lens_buf, name = "tessera" })[1]
      if client and client:supports_method("textDocument/codeLens") then
        pcall(vim.lsp.codelens.refresh, { bufnr = lens_buf })
      end
    end,
  })
end
