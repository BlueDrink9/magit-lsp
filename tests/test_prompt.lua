local MiniTest = require("mini.test")
local T = MiniTest.new_set()

local prompt = require("magit-lsp.prompt")

local ORIGIN_WIN = 1001
local PICKER_WIN = 1002

--- Run one prompt with capturing stubs, restoring them afterwards.
---
--- The select stub moves focus to a picker window before answering, so the
--- result records whether the originating window got focus back.
---@param params table `view/prompt` params
---@param response integer|nil 1-based item index; nil dismisses
---@return table result { sent, select, current_win }
local function run_prompt(params, response)
  local sent, select_calls = {}, {}
  local current_win = ORIGIN_WIN
  local real_select = vim.ui.select
  local real_client = vim.lsp.get_client_by_id
  local real_get_current_win = vim.api.nvim_get_current_win
  local real_win_is_valid = vim.api.nvim_win_is_valid
  local real_set_current_win = vim.api.nvim_set_current_win

  vim.lsp.get_client_by_id = function(id)
    if id == 777 then
      return {
        request = function(_, method, request_params, handler)
          sent[#sent + 1] = { method = method, params = request_params }
          if handler then
            handler(nil, {})
          end
        end,
      }
    end
    return real_client(id)
  end
  vim.api.nvim_get_current_win = function()
    return current_win
  end
  vim.api.nvim_win_is_valid = function(win)
    return win == ORIGIN_WIN
  end
  vim.api.nvim_set_current_win = function(win)
    current_win = win
  end
  vim.ui.select = function(items, select_opts, on_choice)
    select_calls[#select_calls + 1] = { items = vim.deepcopy(items), opts = select_opts }
    -- The picker UI takes focus before the user answers.
    current_win = PICKER_WIN
    on_choice(response and items[response] or nil)
  end

  local ok, err = pcall(prompt.handle, params, 777)
  vim.ui.select = real_select
  vim.lsp.get_client_by_id = real_client
  vim.api.nvim_get_current_win = real_get_current_win
  vim.api.nvim_win_is_valid = real_win_is_valid
  vim.api.nvim_set_current_win = real_set_current_win
  if not ok then
    error(err, 0)
  end
  return { sent = sent, select = select_calls, current_win = current_win }
end

--- The destructive discard confirm shape as the server sends it.
local function discard_confirm(prompt_id)
  return {
    promptId = prompt_id,
    kind = "confirm",
    title = "Discard changes to f.txt?",
    destructive = true,
    default = false,
  }
end

T["cancelling a destructive confirm restores focus and sends cancelled"] = function()
  local result = run_prompt(discard_confirm("prompt-discard-cancel"), nil)
  MiniTest.expect.equality(#result.sent, 1, "one response request")
  MiniTest.expect.equality(result.sent[1].method, "view/promptRespond")
  MiniTest.expect.equality(result.sent[1].params, {
    promptId = "prompt-discard-cancel",
    cancelled = true,
  })
  MiniTest.expect.equality(result.current_win, ORIGIN_WIN, "origin window focused")
end

T["answering a destructive confirm restores focus and sends the boolean"] = function()
  for _, case in ipairs({ { index = 1, answer = false }, { index = 2, answer = true } }) do
    local result = run_prompt(discard_confirm("prompt-discard-answer"), case.index)
    MiniTest.expect.equality(result.select[1].items, { "No", "Yes" }, "destructive order")
    MiniTest.expect.equality(#result.sent, 1, "one response request")
    MiniTest.expect.equality(result.sent[1].method, "view/promptRespond")
    MiniTest.expect.equality(result.sent[1].params, {
      promptId = "prompt-discard-answer",
      cancelled = false,
      value = case.answer,
    })
    MiniTest.expect.equality(result.current_win, ORIGIN_WIN, "origin window focused")
  end
end

return T
