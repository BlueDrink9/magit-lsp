# README screenshots (human-only)

Screenshots are human-executed and optional. No harness, target, or script in
this repository captures, renders, inspects, or invokes tools over images: the
`readme-shots-*` Make targets only drive the editors and assert text or
structured state. A human runs the targets below, checks the asserted end
state with their own eyes, takes the screenshot manually, and saves it into
`docs/img/`. The committed images are optional human-owned assets.

Use a terminal of at least 120x34 for the Neovim shot; anything smaller only
warns and the shot may crop.

Checklist:

1. Run `make readme-shots-nvim`, screenshot as `docs/img/screenshot-nvim.png`.
2. Run `make readme-shots-vscode`, screenshot as `docs/img/screenshot-vscode.png`.
3. Run `make readme-shots-menu`, screenshot as `docs/img/readme-menu.png`.
   This third shot is optional and is not a hero image: it shows the commit
   menu with one switch on and the argument preview visible.
4. Keep the README caption and alt text honest about what each shot shows.
