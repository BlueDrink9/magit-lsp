local MiniTest = require("mini.test")
local child = MiniTest.new_child_neovim()

--- Roots created for one case, removed afterwards.
local roots = {}

--- Create a directory outside the project so Git discovery cannot walk into
--- the surrounding checkout, optionally holding a `.git` file.
---@param gitfile string|nil content of a broken `.git` file
---@return string root
local function make_root(gitfile)
  local root = vim.fn.tempname()
  vim.fn.mkdir(root, "p")
  if gitfile then
    vim.fn.writefile({ gitfile }, root .. "/.git")
  end
  roots[#roots + 1] = root
  return root
end

--- Open `root` in the child and settle on its first notification.
---@param root string
---@return table state
local function open_failure(root)
  return child.lua_get(
    [[
      (function(root)
        NOTIFIED = {}
        vim.notify = function(message, level)
          NOTIFIED[#NOTIFIED + 1] = { message = message, level = level }
        end
        local M = require("magit-lsp")
        M.setup({ root_dir = root })
        local settled = vim.wait(5000, function()
          return #NOTIFIED > 0
        end, 10)
        local displayed = false
        for _, win in ipairs(vim.api.nvim_list_wins()) do
          if vim.bo[vim.api.nvim_win_get_buf(win)].filetype == "magit-lsp" then
            displayed = true
          end
        end
        return {
          settled = settled,
          message = NOTIFIED[1] and NOTIFIED[1].message or nil,
          level = NOTIFIED[1] and NOTIFIED[1].level or nil,
          detail = require("magit-lsp.effects").last_error_detail,
          status = require("magit-lsp.view").status(root) ~= nil,
          displayed = displayed,
        }
      end)(...)
    ]],
    { root }
  )
end

local T = MiniTest.new_set({
  hooks = {
    pre_case = function()
      child.restart({ "-u", "scripts/minimal_init.lua" })
    end,
    post_case = function()
      child.stop()
      for _, root in ipairs(roots) do
        vim.fn.delete(root, "rf")
      end
      roots = {}
    end,
  },
})

T["a plain non-repository folder reports the summary and shows no view"] = function()
  local state = open_failure(make_root(nil))
  MiniTest.expect.equality(state.settled, true, "the open failure settled")
  MiniTest.expect.equality(state.level, vim.log.levels.ERROR)
  MiniTest.expect.equality(
    state.message,
    "magit-lsp open failed: This folder is not inside a Git repository."
  )
  MiniTest.expect.equality(state.detail, nil, "no server detail for this failure")
  MiniTest.expect.equality(state.status, false, "no status view is opened")
  MiniTest.expect.equality(state.displayed, false, "no view buffer is displayed")
end

T["a failed discovery keeps the server detail reachable"] = function()
  local root = make_root("gitdir: /nonexistent/magit-lsp-open-error")
  local state = open_failure(root)
  MiniTest.expect.equality(state.settled, true, "the open failure settled")
  MiniTest.expect.equality(state.level, vim.log.levels.ERROR)
  MiniTest.expect.equality(
    state.message:sub(1, #"magit-lsp open failed: "),
    "magit-lsp open failed: "
  )
  MiniTest.expect.equality(
    state.message:find(":MagitLspErrorDetail", 1, true) ~= nil,
    true,
    "the notification names the detail command"
  )
  MiniTest.expect.equality(
    type(state.detail),
    "string",
    "the server detail is kept for :MagitLspErrorDetail"
  )
  MiniTest.expect.equality(
    state.detail:find("gitfile does not point to a valid repository", 1, true) ~= nil,
    true,
    "the detail holds the server's raw Git output"
  )
  MiniTest.expect.equality(state.status, false, "no status view is opened")
  MiniTest.expect.equality(state.displayed, false, "no view buffer is displayed")
end

return T
