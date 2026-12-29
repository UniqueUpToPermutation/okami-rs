//! [`EffectSettings`]: what the scene's particle effects let an emitter
//! set, for Properties.

use std::collections::BTreeMap;

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Query, Store};
use okami_protocol::scene::{EffectInfo, FieldDefault, SceneEvent, TabEvent};
use okami_visual::{
    ParticleEmitter,
    okami_asset::{ParamValue, ParticleSystem},
};

use super::{EDITED, EditorTab, Edited, PLAY_PHASE, PerTab, Play};

/// What each tab's `effects` last said, on the tab ([`EditorTab`]'s entity).
#[derive(Clone, Default)]
pub struct EffectSettingsState {
    said: BTreeMap<String, EffectInfo>,
}

impl okami_ecs::Component for EffectSettingsState {}

/// Says each tab's `effects { effects }`: of every particle effect its
/// scene's emitters give off, once it has loaded, its rate and its settings
/// (its functions' inputs and its material's parameters) at the effect's
/// own values. Properties shows them under an emitter, which may set its
/// own. Again whenever one changes (the file saved, another effect
/// chosen), all of them: one no emitter has now stays, for when it's
/// chosen again. Not while playing (the world is the game's then).
#[derive(Ports, Default)]
pub struct EffectSettings {
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input]
    pub tabs: In<Query<(EditorTab, Option<EffectSettingsState>)>>,
    #[input]
    pub emitters: In<Query<(ParticleEmitter,)>>,
    #[output]
    pub states: Out<Store<EffectSettingsState>>,
    #[output]
    pub events: Out<Vec<TabEvent>>,
}

#[okami_block::block]
impl Block for EffectSettings {
    fn process(&mut self, io: &Io) {
        if io.read(self.phase).away() {
            return;
        }
        let (tabs, edited_all) = (io.read(self.tabs), io.read(self.edited));
        let emitters = io.read(self.emitters);
        for (tab, (EditorTab { id }, state)) in tabs.view().iter() {
            let Some(root) = edited_all.get(&tab).and_then(|edited| edited.root) else { continue };
            let before = state.map(|s| &s.said);
            let mut now = before.cloned().unwrap_or_default();
            for (_, (emitter,)) in emitters.view().in_scene(root) {
                if let Some(info) = emitter.particles.get().and_then(info) {
                    now.insert(emitter.particles.path().to_owned(), info);
                }
            }
            if before.map_or(!now.is_empty(), |before| *before != now) {
                io.write(self.events).push(TabEvent::new(id.clone(), SceneEvent::Effects { effects: now.clone() }));
                io.write(self.states).set(tab, EffectSettingsState { said: now });
            }
        }
    }
}

/// `effect`'s settings; none while its material loads (or if it can't).
fn info(effect: &ParticleSystem) -> Option<EffectInfo> {
    let material = effect.material.get()?;
    let mut values: Vec<FieldDefault> =
        effect.values.iter().map(|(name, _, value)| FieldDefault { field: name.clone(), value: written(value) }).collect();
    // The material's own for each instance, by its parameters' names (its
    // shader's fields have others).
    for (name, value) in &material.instance_defaults {
        let name = material.parameters.iter().find(|(_, field)| field == name).map_or(name, |(parameter, _)| parameter);
        if !values.iter().any(|v| v.field == *name) {
            values.push(FieldDefault { field: name.clone(), value: written(value) });
        }
    }
    Some(EffectInfo { rate: written(&ParamValue::F32(effect.rate)), values })
}

/// `value` as a file writes it (`1.0`, `[0.0, 1.5]`).
fn written(value: &ParamValue) -> String {
    let list = |numbers: &[f32]| format!("[{}]", numbers.iter().map(|x| format!("{x:?}")).collect::<Vec<_>>().join(", "));
    match value {
        ParamValue::F32(x) => format!("{x:?}"),
        ParamValue::Vec2(v) => list(&v.to_array()),
        ParamValue::Vec3(v) => list(&v.to_array()),
        ParamValue::Vec4(v) => list(&v.to_array()),
    }
}
