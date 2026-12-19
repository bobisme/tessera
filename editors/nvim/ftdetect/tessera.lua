-- *.tes is always Tessera. *.spec is shared with RPM, so only claim files
-- whose first non-blank line is a Tessera contract clause.
vim.filetype.add({
  extension = {
    tes = "tessera",
    spec = function(_, bufnr)
      for _, line in ipairs(vim.api.nvim_buf_get_lines(bufnr, 0, 20, false)) do
        if line:match("%S") then
          if line:match("^%s*requires%s") or line:match("^%s*ensures%s") then
            return "tessera"
          end
          break
        end
      end
      return "spec"
    end,
  },
})
