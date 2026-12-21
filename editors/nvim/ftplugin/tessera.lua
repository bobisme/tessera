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

local views = { "graph", "pipeline", "glyph" }
-- Keep previous reports immutable: a still-open scratch window uses its
-- original dictionary for navigation and reviewed edits.
local cached_view
local function request_view(client, params, receive, buf)
  local base = cached_view
  if base and base.client == client.id then
    params.base = base.handle
  end
  client:request("tessera/viewDelta", params, function(err, result)
    if err and err.code == -32601 then
      params.base = nil
      client:request("tessera/view", params, receive, buf)
      return
    end
    if err and err.code == -32003 and params.base then
      cached_view = nil
      params.base = nil
      request_view(client, params, receive, buf)
      return
    end
    if err then
      receive(err)
      return
    end
    local report = result.full
    if not report then
      if not base or result.base ~= base.handle then
        receive({ message = "Mismatched Tessera view base" })
        return
      end
      report = vim.deepcopy(base.report)
      for _, change in ipairs(result.patch) do
        local node = report
        local parts = vim.split(change.path:sub(2), "/", { plain = true })
        for i, part in ipairs(parts) do
          local key = part:gsub("~1", "/"):gsub("~0", "~")
          if vim.islist(node) then
            key = tonumber(key) + 1
          end
          if i == #parts then
            node[key] = change.value
          else
            node = node[key]
          end
        end
      end
    end
    cached_view = { client = client.id, handle = result.handle, report = report }
    receive(nil, report)
  end, buf)
end

vim.api.nvim_buf_create_user_command(0, "TesseraView", function(command)
  local buf = vim.api.nvim_get_current_buf()
  local win = vim.api.nvim_get_current_win()
  local client = vim.lsp.get_clients({ bufnr = buf, name = "tessera" })[1]
  if not client then
    vim.notify("No active Tessera language server", vim.log.levels.ERROR)
    return
  end
  local tick = vim.api.nvim_buf_get_changedtick(buf)
  local function current()
    return vim.api.nvim_buf_is_loaded(buf) and vim.api.nvim_buf_get_changedtick(buf) == tick
  end
  request_view(client, {
    uri = vim.uri_from_bufnr(buf),
    version = vim.lsp.util.buf_versions[buf],
    view = command.args ~= "" and command.args or "graph",
  }, function(err, report)
    if not current() or vim.api.nvim_get_current_win() ~= win
        or vim.api.nvim_get_current_buf() ~= buf then
      return
    end
    if err then
      vim.notify(err.message, vim.log.levels.ERROR)
      return
    end

    local lines = { "Tessera " .. report.view .. " view  (<Enter> source, e review edit, q close)", report.signature, "" }
    for _, row in ipairs(report.rows) do
      lines[#lines + 1] = (type(row.origin) == "number" and "> " or "  ") .. row.text
    end
    local scratch = vim.api.nvim_create_buf(false, true)
    vim.bo[scratch].bufhidden = "wipe"
    vim.bo[scratch].swapfile = false
    vim.api.nvim_buf_set_lines(scratch, 0, -1, false, lines)
    vim.bo[scratch].modified = false
    vim.bo[scratch].modifiable = false
    vim.bo[scratch].readonly = true
    local view_win = vim.api.nvim_open_win(scratch, true, { win = win, split = "below" })
    vim.keymap.set("n", "q", function()
      vim.api.nvim_win_close(view_win, false)
    end, { buffer = scratch, desc = "Close Tessera view" })
    local function selected_row()
      return report.rows[vim.api.nvim_win_get_cursor(view_win)[1] - 3]
    end
    vim.keymap.set("n", "e", function()
      local row = selected_row()
      local operation = row and row.operation and report.dictionary.operations[row.operation]
      local kind = operation and operation.kind
      if kind ~= "take" and kind ~= "keys_by_count" then
        vim.notify("Select a take or keysByCount operation", vim.log.levels.WARN)
        return
      end
      local function fresh()
        if current() and vim.api.nvim_buf_is_valid(scratch) then
          return true
        end
        vim.notify("Tessera view is stale; reopen it", vim.log.levels.WARN)
        return false
      end
      if not fresh() then
        return
      end
      local document = report.document
      vim.ui.input({ prompt = kind == "take" and "New take count: " or "New direction (asc/desc): " }, function(answer)
        if not answer or not fresh() then
          return
        end
        local value = answer
        if kind == "take" then
          value = answer:match("^%d+$") and tonumber(answer)
          if not value or value > 9007199254740991 then
            vim.notify("Enter a nonnegative integer up to 9007199254740991", vim.log.levels.WARN)
            return
          end
        end
        client:request("tessera/prepareViewEdit", {
          uri = document.uri, version = document.version, snapshot = report.snapshot,
          operation = operation.id, value = value,
        }, function(review_err, review)
          if review_err then
            vim.notify(review_err.message, vim.log.levels.ERROR)
            return
          end
          if not fresh() then
            return
          end
          local message = ("%s → %s\nSharing preserved\n%s"):format(
            review.patch.before, review.patch.after, vim.inspect(review.comparison))
          vim.notify(message, vim.log.levels.INFO, { title = "Tessera edit review" })
          vim.ui.select({ "Cancel", "Apply reviewed edit" }, { prompt = "Tessera edit review" }, function(choice)
            if choice ~= "Apply reviewed edit" or not fresh() then
              return
            end
            client:request("tessera/applyViewEdit", {
              uri = document.uri, version = document.version, review = review.review,
            }, function(apply_err, result)
              if apply_err then
                vim.notify(apply_err.message, vim.log.levels.ERROR)
              elseif fresh() then
                vim.lsp.util.apply_workspace_edit(result.edit, client.offset_encoding)
                vim.api.nvim_win_close(view_win, false)
              end
            end, buf)
          end)
        end, buf)
      end)
    end, { buffer = scratch, desc = "Review a Tessera operation edit" })
    vim.keymap.set("n", "<CR>", function()
      if not current() then
        vim.notify("Tessera source changed; reopen the view", vim.log.levels.WARN)
        return
      end
      local row = selected_row()
      if not row or type(row.origin) ~= "number" then
        return
      end
      local sources = report.dictionary.sources
      local site = sources.sites[row.origin + 1]
      local location = site.location
      local column = 0
      if location.bytes then
        local snapshot = sources.snapshots[site.snapshot + 1]
        column = location.bytes.start - snapshot.line_starts[location.line + 1]
      end
      if vim.api.nvim_win_is_valid(win) and vim.api.nvim_win_get_buf(win) == buf then
        vim.api.nvim_set_current_win(win)
        vim.api.nvim_win_set_cursor(win, { location.line + 1, column })
      end
    end, { buffer = scratch, desc = "Jump to Tessera source" })
  end, buf)
end, {
  nargs = "?",
  complete = function(prefix)
    return vim.tbl_filter(function(view) return vim.startswith(view, prefix) end, views)
  end,
  desc = "Open a read-only Tessera graph, pipeline or glyph view",
})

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

local results = vim.api.nvim_create_namespace("tessera.test")
vim.lsp.commands["tessera.showTest"] = function(command, ctx)
  local client = vim.lsp.get_client_by_id(ctx.client_id)
  if not client then
    return
  end
  local buf = ctx.bufnr
  local tick = vim.api.nvim_buf_get_changedtick(buf)
  client:request("workspace/executeCommand", command, function(err, reply)
    if not vim.api.nvim_buf_is_loaded(buf) or tick ~= vim.api.nvim_buf_get_changedtick(buf) then
      return
    end
    if err then
      vim.notify(err.message, vim.log.levels.ERROR)
    else
      for _, row in ipairs(reply.rows) do
        local result = row.result
        local label = string.upper(result.status)
        if type(result.detail) == "string" then
          label = label .. ": " .. result.detail:gsub("[\r\n]+", " ")
        end
        if type(result.trials) == "table" then
          label = label .. (" (%d valid, %d rejected)"):format(result.trials.valid, result.trials.rejected)
        end
        local colors = {
          passed = "DiagnosticOk",
          failed = "DiagnosticError",
          inconclusive = "DiagnosticWarn",
          unsupported = "DiagnosticWarn",
        }
        vim.api.nvim_buf_clear_namespace(buf, results, row.line, row.line + 1)
        vim.api.nvim_buf_set_extmark(buf, results, row.line, 0, {
          virt_text = { { label, colors[result.status] } },
        })
      end
      vim.notify(reply.message, vim.log.levels.INFO)
    end
  end, ctx.bufnr)
end
local lens_buf = vim.api.nvim_get_current_buf()
vim.api.nvim_create_autocmd({ "TextChanged", "TextChangedI", "TextChangedP" }, {
  group = vim.api.nvim_create_augroup("TesseraResults" .. lens_buf, { clear = true }),
  buffer = lens_buf,
  callback = function()
    vim.api.nvim_buf_clear_namespace(lens_buf, results, 0, -1)
  end,
})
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
