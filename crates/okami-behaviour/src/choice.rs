//! Words from a fixed list, defined in Rust as enums
//! (docs/design/behaviours.md §9): what a node's enum pin takes
//! ([`catalogue::choice`](crate::catalogue::choice)), and the game's
//! signals ([`declare_signals`]).

use std::sync::{Arc, RwLock};

use okami_core::Key;

/// One of the words: a variant's name as files write it, and its doc
/// comment, for an editor's tip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    pub name: &'static str,
    pub doc: &'static str,
}

/// A Rust enum whose variants scene files name, in `snake_case`
/// (`RollDone` is `"roll_done"`). Derive it:
///
/// ```
/// use okami_behaviour::BehaviourEnum;
///
/// /// The game's signals.
/// #[derive(Debug, Clone, Copy, PartialEq, Eq, BehaviourEnum)]
/// enum Signal {
///     /// Open up.
///     Open,
///     /// A roll is over.
///     RollDone,
/// }
/// assert_eq!(Signal::RollDone.name(), "roll_done");
/// assert_eq!(Signal::by_name("open"), Some(Signal::Open));
/// assert_eq!(Signal::CHOICES[0].doc, "Open up.");
/// ```
pub trait BehaviourEnum: Copy + 'static {
    /// Every variant, in order.
    const CHOICES: &'static [Choice];
    fn name(self) -> &'static str;
    fn by_name(name: &str) -> Option<Self>;
}

/// Keys, as `on_key` names them: by their place on a US keyboard, spelt as
/// [`Key`] does (`"KeyA"`, `"ArrowLeft"`), not in `snake_case`.
impl BehaviourEnum for Key {
    const CHOICES: &'static [Choice] = &{
        let mut choices = [Choice { name: "", doc: "" }; Key::ALL.len()];
        let mut i = 0;
        while i < choices.len() {
            choices[i].name = Key::ALL[i].name();
            i += 1;
        }
        choices
    };

    fn name(self) -> &'static str {
        Key::name(self)
    }

    fn by_name(name: &str) -> Option<Self> {
        Key::from_name(name)
    }
}

/// A signal's name: one of the game's ([`BehaviourEnum`]), or what a node's
/// signal pin says (checked when its scene loaded).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SignalName(Arc<str>);

impl SignalName {
    /// As a scene file has it. Rust code gives a variant instead (`From`).
    pub fn from_file(name: Arc<str>) -> Self {
        Self(name)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for SignalName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl<S: BehaviourEnum> From<S> for SignalName {
    fn from(signal: S) -> Self {
        Self(signal.name().into())
    }
}

impl From<SignalName> for Arc<str> {
    fn from(name: SignalName) -> Self {
        name.0
    }
}

/// The game's signals; `None`: nobody said (a tool without the game), so
/// any goes.
static SIGNALS: RwLock<Option<Vec<Choice>>> = RwLock::new(None);

/// Say which signals there are, replacing any said before: from now on a
/// scene naming another doesn't load (a misspelt one would reach nobody, and
/// say nothing). One given twice counts once.
pub fn declare_signals(signals: impl IntoIterator<Item = Choice>) {
    let mut list: Vec<Choice> = Vec::new();
    for signal in signals {
        if !list.iter().any(|s| s.name == signal.name) {
            list.push(signal);
        }
    }
    *SIGNALS.write().unwrap_or_else(|p| p.into_inner()) = Some(list);
}

/// The words of the enums games give the engine's pins ([`PinKind::GameEnum`](crate::catalogue::PinKind::GameEnum)),
/// each with the pin's name for it; `None`: nobody said, so any goes.
static GAME_ENUMS: RwLock<Option<Vec<(&'static str, Choice)>>> = RwLock::new(None);

/// Say which words the games' enums have, each with what it's for (`"costs"`), replacing any said before: from
/// now on a scene naming another doesn't load.
pub fn declare_game_enums(words: Vec<(&'static str, Choice)>) {
    *GAME_ENUMS.write().unwrap_or_else(|p| p.into_inner()) = Some(words);
}

/// The words there are ([`declare_game_enums`]); `None`: nobody said.
pub fn declared_game_enums() -> Option<Vec<(&'static str, Choice)>> {
    GAME_ENUMS.read().unwrap_or_else(|p| p.into_inner()).clone()
}

/// The game's signals ([`declare_signals`]); `None`: nobody said.
pub fn declared_signals() -> Option<Vec<Choice>> {
    SIGNALS.read().unwrap_or_else(|p| p.into_inner()).clone()
}
