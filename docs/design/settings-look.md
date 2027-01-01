# How the settings pages look

Status: **built** (2027-01-02), for every settings page: the project's, the renderer's, audio's, other modules', and their profiles'.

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
- **A number** is a slider with the number beside it, and one edit (one undo) when it's let go
  (`Dragged`). A described setting's is an edit a step instead: the scene editor shows it as it goes. Both draw `okami_ui::number_slider`, as does
  an asset's page in Properties (`PropertyInspector`).
- **`Table`**: checkboxes under headings that are said once (the render layers, the collision layers). One wider than the page scrolls sideways.
- **`add_named`**: the + that asks for a name.

## Steps

All done.

1. The pieces, and **Audio Settings** with its profiles.
2. **Renderer Settings**: the layers a table with its headings once; the described sections (every module's, and profiles') in the same columns.
3. **Project Settings**: the simulation in rows, the collision layers' table.

## The Properties window

The same pieces (branch `feat/properties-look`; `entity.rs`). The owner asked for the basics, and "remove the x button and change deletion to right click on
component -> delete".

- **A component is a card**; its name folds it. Right-clicked anywhere but on a control, it offers **Delete**; there's no ×. So does a behaviour it runs.
- **One pair of columns** for the whole window, controls up to the right edge (`number_box`: a vector's boxes share it evenly).
- **The key's diamond** shows on hovering its row, and always on an animated field. The types' icons are fainter.
- **Ideas not built:** axis colours on vectors, one wide colour swatch, sliders for fields with a range, units in the box, tinted icons, a folded
  component's summary, folding away defaults, bigger previews.
