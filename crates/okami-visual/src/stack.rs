//! The project's **stack of passes** (docs/design/render-stack.md §2): which
//! passes draw the picture, in which order, and what each does with the
//! picture and the depth below it.
//!
//! ```toml
//! # config/render.toml
//! layers = ["scene", "weapon", "hud"]
//! passes = [
//!   { type = "color" },                                      # the first layer's opaque things
//!   { type = "transparent" },                                # its blended ones
//!   { type = "color", layer = "weapon", depth = "clear" },   # the weapon, whatever it's inside of
//!   { type = "transparent", layer = "weapon" },
//!   { type = "post" },                                       # post-processing: tone mapping
//!   { type = "transparent", layer = "hud", depth = "clear" } # screen colours: exposure doesn't touch them
//! ]
//! ```
//!
//! What's in which layer is the scene's to say ([`Layer`](crate::Layer)).

use serde::Deserialize;

/// What a pass does with what's below it: the picture, or the depth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Below {
    /// Draw over it (depth: only in front of it).
    #[default]
    Keep,
    /// Start from nothing.
    Clear,
}

/// One entry of `passes`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum StackPass {
    /// A layer's opaque things, cut-outs too.
    Color(#[serde(default)] LayerPass),
    /// A layer's blended things, back to front.
    Transparent(#[serde(default)] LayerPass),
    /// Where post-processing happens: the camera's, which ends in tone
    /// mapping. Passes before it draw light, passes after it screen colours
    /// (0 to 1, shown as they are: a HUD). What it does is the scene's to say, not the project's.
    Post {},
}

/// A pass that draws a layer.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LayerPass {
    /// `None`: the first.
    pub layer: Option<String>,
    pub color: Below,
    pub depth: Below,
}

/// What a pass clears before it draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Clears {
    pub color: bool,
    pub depth: bool,
}

/// What a [`DrawnPass`] draws of its layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Draws {
    Opaque,
    Blended,
}

/// A pass that draws, as its block is made from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawnPass {
    /// Its block's name: `scene color pass`.
    pub name: String,
    /// Which layer, by index.
    pub layer: usize,
    pub draws: Draws,
    /// The first of the stack clears both, whatever it says.
    pub clears: Clears,
    /// It comes after `post`: drawn over the picture as the screen shows it.
    pub display: bool,
}

/// A stack that was checked ([`new`](Self::new)): one that can be drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderStack {
    layers: Vec<String>,
    passes: Vec<StackPass>,
}

impl Default for RenderStack {
    /// One layer, `scene`: what's opaque, what's blended, tone mapping.
    fn default() -> Self {
        let passes = vec![StackPass::Color(LayerPass::default()), StackPass::Transparent(LayerPass::default()), StackPass::Post {}];
        Self { layers: vec!["scene".to_owned()], passes }
    }
}

impl RenderStack {
    /// `passes` over `layers`, or what's wrong with them. Without a `post`
    /// there's one at the end: something must bring the light to the screen.
    pub fn new(layers: Vec<String>, mut passes: Vec<StackPass>) -> Result<Self, String> {
        let Some(first) = layers.first() else { return Err("`layers` is empty: name at least one".into()) };
        if let Some((i, twice)) = layers.iter().enumerate().find(|(i, layer)| layers[..*i].contains(layer)) {
            return Err(format!("`layers`: \"{twice}\" is there twice (again as number {})", i + 1));
        }
        if layers.len() > crate::MAX_LAYERS {
            return Err(format!("`layers`: {} of them, at most {}", layers.len(), crate::MAX_LAYERS));
        }
        if layers.iter().any(String::is_empty) {
            return Err("`layers`: a layer without a name".into());
        }
        // (layer, what of it) drawn so far.
        let mut drawn: Vec<(&str, Draws)> = Vec::new();
        let mut post = false;
        for (i, pass) in passes.iter().enumerate() {
            let at = format!("`passes`, number {}", i + 1);
            let (settings, draws) = match pass {
                StackPass::Color(settings) => (settings, Draws::Opaque),
                StackPass::Transparent(settings) => (settings, Draws::Blended),
                StackPass::Post {} => {
                    if std::mem::replace(&mut post, true) {
                        return Err(format!("{at}: a second `post`"));
                    }
                    continue;
                }
            };
            if post && settings.color == Below::Clear {
                return Err(format!("{at}: `color = \"clear\"` after `post` would throw the whole picture away"));
            }
            let layer = settings.layer.as_deref().unwrap_or(first);
            if !layers.iter().any(|l| l == layer) {
                return Err(format!("{at}: no layer \"{layer}\" in `layers` ({})", layers.join(", ")));
            }
            if drawn.contains(&(layer, draws)) {
                return Err(format!("{at}: \"{layer}\" has a pass like it already"));
            }
            drawn.push((layer, draws));
            // Blended things write no depth: what's opaque would paint over them.
            let blended_first = draws == Draws::Opaque && drawn.contains(&(layer, Draws::Blended));
            if blended_first {
                return Err(format!("{at}: the `color` pass of \"{layer}\" must come before its `transparent` one"));
            }
        }
        if !post {
            passes.push(StackPass::Post {});
        }
        Ok(Self { layers, passes })
    }

    pub fn layers(&self) -> &[String] {
        &self.layers
    }

    pub fn passes(&self) -> &[StackPass] {
        &self.passes
    }

    /// The passes that draw, in order.
    pub fn drawn(&self) -> Vec<DrawnPass> {
        let mut drawn: Vec<DrawnPass> = Vec::new();
        let mut display = false;
        for pass in &self.passes {
            let (settings, draws, what) = match pass {
                StackPass::Color(settings) => (settings, Draws::Opaque, "color pass"),
                StackPass::Transparent(settings) => (settings, Draws::Blended, "transparent pass"),
                StackPass::Post {} => {
                    display = true;
                    continue;
                }
            };
            let layer = settings.layer.as_ref().and_then(|name| self.layers.iter().position(|l| l == name)).unwrap_or(0);
            let of = self.layers.get(layer).map_or("", String::as_str);
            // (After `post` there's a picture and a depth, cleared at least.)
            let first = drawn.is_empty() && !display;
            let clears = Clears { color: first || settings.color == Below::Clear, depth: first || settings.depth == Below::Clear };
            drawn.push(DrawnPass { name: format!("{of} {what}"), layer, draws, clears, display });
        }
        drawn
    }

    /// The layers no pass draws: nothing in them is seen.
    pub fn undrawn(&self) -> impl Iterator<Item = &str> {
        let drawn = self.drawn();
        self.layers.iter().enumerate().filter(move |(i, _)| drawn.iter().all(|pass| pass.layer != *i)).map(|(_, name)| name.as_str())
    }
}

/// Passes of the stack drawn in one render pass of the GPU's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Run {
    /// What it starts by clearing.
    pub clears: Clears,
    /// Which passes, by index.
    pub passes: Vec<usize>,
}

/// Share the stack's passes (what each clears, whether it draws anything)
/// out among as few render passes of the GPU's as can be: phones' GPUs and
/// Apple's write the whole picture out and read it back between two. Only a
/// clear needs another; one that has nothing to draw leaves its clear to the
/// next that has. The first run clears both (there's nothing to keep).
pub(crate) fn runs(passes: impl IntoIterator<Item = (Clears, bool)>) -> Vec<Run> {
    runs_over(Clears { color: true, depth: true }, passes)
}

/// [`runs`], over what's there already but for what's `due` to be cleared.
pub(crate) fn runs_over(mut due: Clears, passes: impl IntoIterator<Item = (Clears, bool)>) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for (i, (clears, draws)) in passes.into_iter().enumerate() {
        due.color |= clears.color;
        due.depth |= clears.depth;
        if !draws {
            continue;
        }
        match runs.last_mut() {
            Some(run) if due == Clears::default() => run.passes.push(i),
            _ => runs.push(Run { clears: std::mem::take(&mut due), passes: vec![i] }),
        }
    }
    // A picture cleared last is seen; depth isn't.
    if due.color {
        runs.push(Run { clears: due, passes: Vec::new() });
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Deserialize)]
    struct File {
        passes: Vec<StackPass>,
    }

    fn stack(passes: &str) -> Result<RenderStack, String> {
        let file: File = toml::from_str(&format!("passes = [{passes}]")).map_err(|e| e.to_string())?;
        RenderStack::new(vec!["scene".into()], file.passes)
    }

    fn cleared(color: bool, depth: bool) -> Clears {
        Clears { color, depth }
    }

    #[test]
    fn the_default_written_out_is_the_default() {
        let written = stack(r#"{ type = "color" }, { type = "transparent" }, { type = "post" }"#).unwrap();
        assert_eq!(written, RenderStack::default());
        assert_eq!(stack(r#"{ type = "color" }, { type = "transparent" }"#).unwrap(), written, "`post` is added");
        let drawn = written.drawn();
        let names: Vec<_> = drawn.iter().map(|p| (p.name.as_str(), p.draws, p.clears)).collect();
        assert_eq!(
            names,
            [("scene color pass", Draws::Opaque, cleared(true, true)), ("scene transparent pass", Draws::Blended, cleared(false, false))]
        );
    }

    #[test]
    fn a_pass_says_what_it_clears() {
        let drawn = stack(r#"{ type = "color", layer = "scene" }, { type = "transparent", depth = "clear" }"#).unwrap().drawn();
        assert_eq!(drawn[1].clears, cleared(false, true));
    }

    #[test]
    fn mistakes_are_told() {
        for (passes, says) in [
            (r#"{ type = "color", layer = "weapon" }"#, "no layer \"weapon\""),
            (r#"{ type = "colour" }"#, "unknown variant `colour`"),
            (r#"{ type = "color", dpeth = "clear" }"#, "dpeth"),
            (r#"{ type = "color", depth = "wipe" }"#, "unknown variant `wipe`"),
            (r#"{ type = "post", depth = "clear" }"#, "depth"),
            (r#"{ type = "transparent" }, { type = "color" }"#, "number 2: the `color` pass of \"scene\" must come before"),
            (r#"{ type = "color" }, { type = "color" }"#, "has a pass like it already"),
            (r#"{ type = "color" }, { type = "post" }, { type = "post" }"#, "a second `post`"),
            (r#"{ type = "color" }, { type = "post" }, { type = "transparent", color = "clear" }"#, "throw the whole picture away"),
            (r#"{ type = "transparent" }, { type = "post" }, { type = "color" }"#, "must come before"),
        ] {
            let err = stack(passes).unwrap_err();
            assert!(err.contains(says), "{passes}: {err}");
        }
        let layers = |names: &[&str]| RenderStack::new(names.iter().map(|&n| n.into()).collect(), Vec::new()).unwrap_err();
        assert!(layers(&[]).contains("empty"));
        assert!(layers(&["a", "a"]).contains("twice"));
        assert!(layers(&["a", ""]).contains("without a name"));
        let many: Vec<String> = (0..=crate::MAX_LAYERS).map(|i| format!("l{i}")).collect();
        assert!(RenderStack::new(many, Vec::new()).unwrap_err().contains("at most"));
    }

    #[test]
    fn a_pass_draws_its_layer() {
        let file: File = toml::from_str(
            r#"passes = [{ type = "color" }, { type = "color", layer = "weapon", depth = "clear" }, { type = "transparent", layer = "weapon" }]"#,
        )
        .unwrap();
        let stack = RenderStack::new(["scene", "weapon", "hud"].map(String::from).into(), file.passes).unwrap();
        let drawn = stack.drawn();
        let passes: Vec<_> = drawn.iter().map(|p| (p.name.as_str(), p.layer, p.clears.depth)).collect();
        assert_eq!(passes, [("scene color pass", 0, true), ("weapon color pass", 1, true), ("weapon transparent pass", 1, false)]);
        assert_eq!(stack.undrawn().collect::<Vec<_>>(), ["hud"]);
    }

    #[test]
    fn what_comes_after_post_draws_on_the_screen() {
        let drawn = stack(r#"{ type = "color" }, { type = "post" }, { type = "transparent", depth = "clear" }"#).unwrap().drawn();
        assert_eq!(drawn.iter().map(|p| p.display).collect::<Vec<_>>(), [false, true]);
        assert_eq!(drawn[1].clears, cleared(false, true));
        // Nothing before `post`: the picture is still cleared (`runs`), the sky not drawn after it.
        let drawn = stack(r#"{ type = "post" }, { type = "color" }"#).unwrap().drawn();
        assert_eq!((drawn[0].display, drawn[0].clears), (true, cleared(false, false)));
    }

    #[test]
    fn only_a_clear_starts_another_render_pass() {
        let (keep, both) = (cleared(false, false), cleared(true, true));
        let depth = cleared(false, true);
        let run = |clears, passes: &[usize]| Run { clears, passes: passes.to_vec() };
        // The default, and debug drawing.
        assert_eq!(runs([(both, true), (keep, true), (keep, true)]), [run(both, &[0, 1, 2])]);
        assert_eq!(runs([(both, true), (depth, true), (keep, true)]), [run(both, &[0]), run(depth, &[1, 2])]);
        // Nothing to draw: its clear goes to the next.
        assert_eq!(runs([(both, true), (depth, false), (keep, true)]), [run(both, &[0]), run(depth, &[2])]);
        assert_eq!(runs([(both, false), (depth, true)]), [run(both, &[1])]);
        // Cleared all the same when nothing draws, but for a depth nobody sees.
        assert_eq!(runs([(both, false), (keep, false)]), [run(both, &[])]);
        assert_eq!(runs([]), [run(both, &[])]);
        // Over a picture that's there.
        assert_eq!(runs_over(keep, [(keep, true), (depth, true)]), [run(keep, &[0]), run(depth, &[1])]);
        assert_eq!(runs_over(keep, [(depth, false)]), []);
        assert_eq!(runs([(both, true), (depth, false)]), [run(both, &[0])]);
        assert_eq!(runs([(both, true), (both, false)]), [run(both, &[0]), run(both, &[])]);
    }
}
