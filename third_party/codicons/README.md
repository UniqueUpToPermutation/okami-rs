# Codicons

VS Code's icon font, from [`@vscode/codicons`](https://github.com/microsoft/vscode-codicons)
version 0.0.46-24 (npm's `latest`), `dist/codicon.ttf`, unmodified.

Licence: the icons are © Microsoft Corporation, licensed under Creative
Commons Attribution 4.0 International ([LICENSE](LICENSE)).

Also `dist/codicon.csv`, unmodified: the font's name table (`short_name,
character, unicode`), so icons can be looked up by the names VS Code uses
(`icons::by_name`; a workstream's icon is chosen by name).

Used by `enso-ui` (`icons.rs`), so the compute-graph view, which runs in the
VS Code extension, shows the same icons as VS Code itself. The scene editor's menu has a few
of them as SVG (`tools/okami-vscode/media/menuIcons.js`). To update: `npm
pack @vscode/codicons`, copy `dist/codicon.ttf` and `dist/codicon.csv`
here, and run enso-ui's tests (they check the constants in `icons.rs`
against the table, and that the font has every icon enso uses).
