--- README Neovim hero shot, manual companion to
--- tests/ui/scenarios/readme-nvim-shot.scn (T121 Part 1/2).
---
--- Human-owned flow: open the `readme-shot` fixture in real Neovim (vim
--- profile), `:luafile` this script in the status buffer, then take the
--- screenshot by hand. This script captures no images and never fails on a
--- small terminal: below 120x34 it only warns, since the real-UI harness
--- terminal size is fixed and cropping is the human's call.
---
--- The steps mirror the automated scenario one-to-one: stage the first hunk
--- with `s`, stage the retry-backoff line with real visual mode (`V s`),
--- leave the last hunk expanded, and open the dispatch help menu (`g ?`).

local MIN_COLS, MIN_ROWS = 120, 34

if vim.o.columns < MIN_COLS or vim.o.lines < MIN_ROWS then
  vim.notify(
    string.format(
      "readme shot: terminal %dx%d is below %dx%d; the shot may crop (continuing)",
      vim.o.columns,
      vim.o.lines,
      MIN_COLS,
      MIN_ROWS
    ),
    vim.log.levels.WARN
  )
end

local STEPS = {
  { pattern = "@@ %-2,7 %+2,7 @@", keys = "s" },
  { pattern = "+retry_backoff_ms = 750", keys = "Vs" },
  { keys = "g?" },
}

local function feed(step)
  if step.pattern then
    vim.fn.search(step.pattern, "w")
  end
  vim.api.nvim_feedkeys(
    vim.api.nvim_replace_termcodes(step.keys .. "<Esc>", true, false, true),
    "m",
    false
  )
end

local function run(index)
  if index > #STEPS then
    return
  end
  feed(STEPS[index])
  vim.defer_fn(function()
    run(index + 1)
  end, 600)
end

run(1)
