# How the settings pages look

Status: **the audio page built** (2027-01-02); the renderer's, the project's and other modules' to follow.

The owner: "The settings panel looks super ugly. I think this is probably a combination of things, but one could be way too much text."

## What a page is built of

`okami-webview`'s `settings_ui.rs`; a page draws nothing of these kinds by itself.

- **`header`**: the page's icon and name, large; whose and which file, small, below. When an edit counts is a few words at the right ("On restart"),
  the whole of it on hovering them.
- **`section`**: a heading, space above it, and its + at the right. No lines, no indent.
- **`Form::row`**: names and controls in the **same two columns down the whole page**, whatever they're in.
- **`card`**: what belongs together (a bus), on a faint shade instead of in an outline. Click its name to close it.
- **Text is in tooltips**: a name's own, or an ⓘ where a whole section needs it. What stays in sight: warnings, and why a page is empty.
- **What's seldom used shows on hovering its row** (`Hovered`: remove, move up), and is in the row's right-click menu too. What adds is a +.
- **A number** is a slider with the number beside it, and one edit (one undo) when it's let go.

## Steps

1. The pieces, and **Audio Settings** with its profiles. Done.
2. **Renderer Settings**: the layers a table with its headings once; the described sections (every module's, and profiles') in `Form` rows.
3. **Project Settings**: the simulation in rows, the collision layers' table.
