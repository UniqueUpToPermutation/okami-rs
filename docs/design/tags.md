# Design: tags (finding entities by what they are)

**Status:** built (2026-12-11).

## Owner's brief (2026-12-11)

> I think we should do this kind of thing with a tag system. We should
> define a collection of tags and allow the user to query the children of
> the parent for the player. [...] tags should be implemented as hash sets
> in the ECS.

"This kind of thing": a game's controller found its player by going up two
parents and down by two names, which a rename or a regrouping broke.

## The collection

A project declares its tags in `config/engine.toml`:

```toml
[modules.sim]
tags = ["player", "goal"]
```

A tag is letters, digits, `_` and `-`. A scene with another one doesn't
load, and says which there are: a misspelt tag would otherwise find nothing
and say nothing. A tool without the project's config (the content build,
thumbnails) lets any by.

## On an entity

```toml
[entity.Tags]
player = true
```

A component, so Properties adds it as any other, and shows every tag of the
project as a checkbox (the registry's defaults for `Tags`).

## In the ECS

The world keeps **a hash set of entities per tag**, from the entities'
`Tags`, as it keeps `Children` from `Parent`: set, replaced, removed,
despawned. Has this entity that tag, and who has it, are each one look-up.

- In a block: `#[input] tagged: In<Tagged>` (database load feeds it), then
  `tagged.view().has(entity, "goal")`, `.all("player")`; one scene's:
  `.in_scene("player", root)` (scene-forest.md step 4).
- Outside one: `World::tagged("player")`.

A hash set has no order, so nothing a step does may hang on the order of
`all`: sort, or go through `Children`, which has one.

## In a behaviour

`child { of?, tag }`: the child of `of` (itself, left out) with that tag;
the first, in the children's order, if there are several. The player beside
a controller:

```toml
player = { op = "child", of = "parent", tag = "player" }
```
