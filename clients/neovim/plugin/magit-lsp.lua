--- Register the Neovim entry command when Neovim loads plugins.
---
--- The command only forwards to the public `magit-lsp.open` path, so loading
--- this file never starts a session, reads configuration or calls `setup()`.

if vim.g.loaded_magit_lsp then
  return
end
vim.g.loaded_magit_lsp = true

vim.api.nvim_create_user_command("Magit", function(opts)
  require("magit-lsp").open(opts.args ~= "" and opts.args or nil)
end, {
  nargs = "?",
  complete = "dir",
  desc = "Open the magit-lsp status view",
})

--- The initialized magit-lsp server, if one is running for this editor.
---@return table|nil
local function initialized_client()
  for _, client in ipairs(vim.lsp.get_clients({ name = "magit-lsp" })) do
    if client.initialized then
      return client
    end
  end
end

--- Open `path` for editing, creating its parent directory when missing.
---@param path string
local function open_config(path)
  local dir = vim.fn.fnamemodify(path, ":h")
  if dir ~= "" and vim.fn.isdirectory(dir) == 0 then
    vim.fn.mkdir(dir, "p")
  end
  vim.cmd.edit(vim.fn.fnameescape(path))
end

--- Ask the server for the config path once it has answered `initialize`.
---@param remaining integer deferred polls left before reporting failure
local function request_config_path(remaining)
  local client = initialized_client()
  if not client then
    if remaining > 0 then
      vim.defer_fn(function()
        request_config_path(remaining - 1)
      end, 20)
    else
      vim.notify("magit-lsp: no server to resolve the config path", vim.log.levels.ERROR)
    end
    return
  end
  client:request("magit/configPath", {}, function(err, result)
    vim.schedule(function()
      local path = not err and type(result) == "table" and result.path
      if type(path) == "string" and path ~= "" then
        open_config(path)
      else
        vim.notify("magit-lsp: the server did not report a config path", vim.log.levels.ERROR)
      end
    end)
  end)
end

vim.api.nvim_create_user_command("MagitConfig", function()
  -- No session yet: start the usual one for the current directory; the request
  -- follows as soon as it has answered `initialize`.
  if not initialized_client() then
    require("magit-lsp").setup({})
  end
  request_config_path(250)
end, {
  nargs = 0,
  desc = "Edit the magit-lsp configuration file",
})
