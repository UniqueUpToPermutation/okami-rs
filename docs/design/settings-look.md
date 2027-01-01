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
- **A vector of two or three** has a red, green and blue edge on its boxes (`axis_edge`), the gizmo's colours.
- **A colour** is one swatch as wide as the column; its numbers are in the picker, linear, as files write them.
- **A number with a range** (`ComponentRegistry::set_range`, a behaviour's `#[range]`) is a slider; in a vector, its boxes drag within it.
  A value outside it in the file stays until it's edited. Written whole (`3`), it goes by whole steps.
- **Units** are told by the end of a field's name (`unit_of`: `_degrees`, `_db`, `_hz`, `_seconds`), which is left off it. Files are as they were.
- **A folded component says what it is** beside its name (`Summary`): of what the file writes, its colours, its words and assets, its first
  number or vector (a `Transform`'s place). A ⚠ if something in it is wrong: a word it can't be, a file that's gone. Nothing in it is by component.
- **Ideas not built:** tinted icons, folding away defaults, bigger previews.

## The node graphs

One canvas draws them all (`okami_ui::canvas`), so the Behaviours, State Machines, material and workstream graphs share it.

- **A node is a solid card** with a heading: in Behaviours in its kind's colour, elsewhere a lighter shade. The heading is one line, a little taller than a row of pins: the title in its middle, what it does part of it,
  after a dot (`spin · play`; the owner, of it on a second line: "the header is not proportionate", and smaller beside it: "looks weird"). A state's animations are in its body. Outlines are faint but for the
  selected node's.
- **Wires are quiet**, but for those on the selected node or the one under the pointer.
- **A machine's first state has a tab, *Start***; the one a preview is in is green.
- **One bar** (`graph_bar.rs`), as the Timeline's: the name once, renaming and deleting behind a gear, how to use the graph in an ⓘ.

## The content browser

Shown to the owner as a picture first ("This is good. Start"). `assets.rs` draws its files and folders, the Scenes view's and the asset pickers'.

- **A folder is a row**, its icon and name: it has no picture to show.
- **A file is a card**, its picture to the edges, its kind told by a small coloured icon beside the name (`kind_glyph`), not by a second line. A
  picture about the card's shape fills it; a longer one, a strip of tiles, is shown whole. The whole path is on hover.
- **What's chosen has a blue outline**, not a blue block: the picture stays as it is. The button that goes inside shows on hover.
- **One line on top:** the path, the filter in the middle, and at the right + (a new folder, importing), the size behind an icon, and Build, the
  one button that's filled.
- **Inside a scene, what it has none of isn't shown.** In a picker, outputs are under the file they're from.

## The generator inspector

The owner, of the generator graphs: "Those could use a similar visual refresh". Its canvas had it with the other graphs'; now what's round it too.

- **Two lines on top, not three**: which output is shown, its file after it in grey; then the tabs, the one shown underlined in blue
  (`settings_ui::tab`), with the graph's tools at their right. The way back out of a function has a line only inside one.
- **No frame round the graph**, as in Behaviours. It's fitted beside the preview, and again when the view's or the preview's size changes, until the
  person moves it; a small graph isn't blown up.
- **Bindings are cards** in the settings' two columns: a colour one swatch, a type only its icon (its name on hover). Errors are cards too.

## The scene editor's bars

Its one row of buttons had run out of room: a terrain's tools covered the view's, and in a narrow editor Play. The owner picked this from a picture,
and said of the text: "it is very hard to read".

- **A bar for each job, where it's looked for**: how the scene is shown, top left; Play, top middle, with its name; the gizmo's tools and the snapping
  down the left; a brush's tools at the bottom, only while there's a brush; what's seldom used in "…", top right.
- **Solid, never see-through**, and nothing written on the picture itself: text over a sky can't be read. 13 pixels at least, near white (near black in
  a light theme), nothing greyed but what can't be used. Shortcuts' notes and menus' details may be 12.
- **Names where there's room**: modes, views, steps. Tools that are only icons say what they do on hover.
- **What a click does** is said over the brush's bar: a dot tells adding (blue), replacing (amber) and erasing (red).
- **Narrow views**: Play goes to the right, then the names go, and the brush's bar wraps. No bar covers another from 420 pixels up.

## Menus and drop-downs

The owner: the drop-downs look "kinda weak compared to vscode". Every one in the panels is drawn by `okami_ui`'s `menus.rs`, in the colours of VS
Code's own themes (Dark Modern, Light Modern; another theme's aren't read).

- **A drop-down is a field** with a thin chevron, its edge blue while it's open. Made by `okami_ui::drop_down`, never `egui::ComboBox` itself.
- **A menu's rows light up whole, in blue**, under the pointer. The current choice is grey, so that only one row is blue.
- **A row opening another menu** ends in a chevron: `okami_ui::submenu`.
- **Nothing else to ask for**: any button in a menu is a row, one beside another a small button, a text field a field.
