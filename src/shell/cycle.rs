//! ^A Space (`world_shell`): from the world on screen through the shell worlds, in
//! alphabetical order, and back to the world it started from. Each interface has its own
//! place in the round, as it has its own current world.
//!
//! ^A is a key of its own (home), so the chord can't simply wait for its second half the
//! way ^X does: in an ordinary world ^A acts at once and a Space right after it switches
//! (`Cycle::step`); in a live shell, where a ^A can't be taken back once the program has
//! it, it is held until the next key or the chord window's end (`Cycle::shell_step`).

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers};

use crate::keybindings::{escape_key_to_token, key_event_to_token, KeyBindings};
use crate::keynames::{parse_key_name, KeySeq, KeyToken};
use crate::shell::keys::key_from_crossterm;
use crate::websocket::ShellKey;

pub const ACTION: &str = "world_shell";
/// Its default key.
pub const DEFAULT_KEY: &str = "^ASpace";

/// A world, as the round sees it.
#[derive(Debug, Clone, Copy)]
pub struct Place<'a> {
    pub name: &'a str,
    pub shell: bool,
    pub connected: bool,
    pub activity: bool,
}

/// Where `world_shell` goes from `current`: the shell worlds by name (hidden ones too:
/// Hide keeps a shell out of the other worlds' way, and this key is only for shells), then
/// `from`, the last world on screen here that wasn't one. With that unknown (a restart on
/// a shell world) or gone, a connected world, else any. `skip`: a split's other pane.
/// None: nowhere to go. app.js `nextShellWorld` is the same rule.
pub fn next(worlds: &[Place], current: usize, from: Option<&str>, skip: &[usize]) -> Option<usize> {
    let named = |i: &usize| (worlds[*i].name.to_lowercase(), *i);
    let (mut shells, others): (Vec<usize>, Vec<usize>) =
        (0..worlds.len()).filter(|i| !skip.contains(i)).partition(|&i| worlds[i].shell);
    shells.sort_by_key(named);
    let target = match shells.iter().position(|&i| i == current) {
        None => shells.first().copied(),
        Some(at) => shells.get(at + 1).copied()
            .or_else(|| others.iter().copied().find(|&i| from == Some(worlds[i].name)))
            .or_else(|| others.iter().copied().filter(|&i| !worlds[i].activity).min_by_key(|i| (!worlds[*i].connected, named(i))))
            .or(shells.first().copied()),
    };
    target.filter(|&i| i != current)
}

/// Whether this binding makes its first key wait as any chord's does (`chords`, native
/// `Keys`): not one of `world_shell`'s whose first key acts by itself (`Cycle` has those),
/// nor any with no shell world to go to.
pub fn waits(key: &str, action: &str, alone: impl Fn(&str) -> bool, can: bool) -> bool {
    action != ACTION
        || (can && parse_key_name(key).is_ok_and(|seq| !alone(&KeySeq(seq.0[..1].to_vec()).canonical())))
}

/// The two-key bindings of `world_shell`, as their two tokens.
fn chords(bindings: &KeyBindings) -> impl Iterator<Item = (KeyToken, KeyToken)> + '_ {
    bindings.bindings.iter().filter(|(_, action)| action.as_str() == ACTION).filter_map(|(key, _)| {
        match parse_key_name(key).ok()?.0.as_slice() {
            [first, second] => Some((first.clone(), second.clone())),
            _ => None,
        }
    })
}

/// A key held back from the shell.
#[derive(Debug, Clone)]
struct Held {
    key: ShellKey,
    token: KeyToken,
    at: Instant,
}

/// What a key means in a live shell world, as far as the chord goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellStep {
    /// The chord is complete: switch.
    Switch,
    /// Kept back; nothing to do until the next key or `Cycle::release_due`.
    Hold,
    /// Not the chord's: handle it as ever.
    Pass,
}

/// One interface's half-pressed `world_shell` chord.
#[derive(Debug, Clone, Default)]
pub struct Cycle {
    /// The first key, which has already acted: when, and the input's cursor and length
    /// before it did.
    armed: Option<(KeyToken, Instant, (usize, usize))>,
    held: Option<Held>,
}

impl Cycle {
    pub fn cancel(&mut self) {
        *self = Self::default();
    }

    /// One key in an ordinary world, before the chord machinery proper. `input`: the
    /// input's cursor and length now. `alone`: whether a key does something by itself (one
    /// that doesn't is an ordinary chord prefix). `can`: there is a shell world to go to.
    /// Some: the chord's key name, and the cursor to put back if the text is still that
    /// long (^A moved it).
    #[allow(clippy::too_many_arguments)]
    pub fn step(&mut self, bindings: &KeyBindings, code: KeyCode, mods: KeyModifiers, now: Instant, window: Duration,
        input: (usize, usize), alone: impl Fn(&str) -> bool, can: impl Fn() -> bool) -> Option<(String, (usize, usize))> {
        if let Some((first, at, before)) = self.armed.take() {
            if now.duration_since(at) < window {
                if let Some(second) = escape_key_to_token(code, mods) {
                    if chords(bindings).any(|(a, b)| a == first && b == second) {
                        return Some((KeySeq(vec![first, second]).canonical(), before));
                    }
                }
            }
        }
        let token = key_event_to_token(code, mods)?;
        if chords(bindings).any(|(a, _)| a == token) && alone(&KeySeq(vec![token.clone()]).canonical()) && can() {
            self.armed = Some((token, now, input));
        }
        None
    }

    /// One key in a live shell world. The first value is a key held back that the shell
    /// gets now, before anything else.
    pub fn shell_step(&mut self, bindings: &KeyBindings, code: KeyCode, mods: KeyModifiers, now: Instant, window: Duration,
        can: impl Fn() -> bool) -> (Option<ShellKey>, ShellStep) {
        let mut late = None;
        if let Some(held) = self.held.take() {
            let second = escape_key_to_token(code, mods).filter(|_| now.duration_since(held.at) < window);
            if second.is_some_and(|s| chords(bindings).any(|(a, b)| a == held.token && b == s)) {
                return (None, ShellStep::Switch);
            }
            late = Some(held.key);
        }
        let hold = key_event_to_token(code, mods).filter(|t| chords(bindings).any(|(a, _)| a == *t) && can());
        match (hold, key_from_crossterm(code, mods)) {
            (Some(token), Some(key)) => {
                self.held = Some(Held { key, token, at: now });
                (late, ShellStep::Hold)
            }
            _ => (late, ShellStep::Pass),
        }
    }

    /// The held key, for text that must not overtake it (a paste, an input method).
    pub fn release(&mut self) -> Option<ShellKey> {
        self.held.take().map(|h| h.key)
    }

    /// When the held key goes to the shell by itself.
    pub fn due(&self, window: Duration) -> Option<Instant> {
        self.held.as_ref().map(|h| h.at + window)
    }

    /// The held key, once its window has passed.
    pub fn release_due(&mut self, now: Instant, window: Duration) -> Option<ShellKey> {
        if self.due(window).is_some_and(|due| now >= due) { self.release() } else { None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: Duration = Duration::from_millis(500);
    const CTRL: KeyModifiers = KeyModifiers::CONTROL;
    const NONE: KeyModifiers = KeyModifiers::NONE;

    #[test]
    fn it_goes_round_the_shells_by_name_and_back() {
        let place = |&(name, shell, connected): &(&'static str, bool, bool)| Place { name, shell, connected, activity: name == "Activity" };
        let next = |worlds: &[(&'static str, bool, bool)], at, from, skip: &[usize]| {
            super::next(&worlds.iter().map(place).collect::<Vec<_>>(), at, from, skip)
        };
        let worlds = [("zsh", true, true), ("Mud", false, false), ("bash", true, true), ("Other", false, true), ("Fish", true, false), ("Activity", false, false)];
        // Mud -> bash -> Fish -> zsh -> Mud
        assert_eq!(next(&worlds, 1, None, &[]), Some(2));
        assert_eq!(next(&worlds, 2, Some("Mud"), &[]), Some(4));
        assert_eq!(next(&worlds, 4, Some("Mud"), &[]), Some(0));
        assert_eq!(next(&worlds, 0, Some("Mud"), &[]), Some(1));
        // The Activity world is a world to come back to, too.
        assert_eq!(next(&worlds, 0, Some("Activity"), &[]), Some(5));
        // Where it came from is unknown or gone: a connected world, else any but Activity.
        assert_eq!(next(&worlds, 0, None, &[]), Some(3));
        assert_eq!(next(&worlds, 0, Some("Gone"), &[3]), Some(1));
        // Never onto a split's other pane.
        assert_eq!(next(&worlds, 1, None, &[2]), Some(4));
        // Only shells: round them. Nowhere to go: nothing.
        assert_eq!(next(&[("b", true, true), ("a", true, true)], 0, None, &[]), Some(1));
        assert_eq!(next(&[("Mud", false, true)], 0, None, &[]), None);
        assert_eq!(next(&[("sh", true, true), ("Activity", false, false)], 0, None, &[]), None);
    }

    #[test]
    fn in_a_world_the_first_key_is_never_kept_back() {
        let b = KeyBindings::defaults();
        let mut c = Cycle::default();
        let t = Instant::now();
        let key = |c: &mut Cycle, code, mods, t, can: bool| c.step(&b, code, mods, t, W, (3, 9), |_| true, || can);
        assert_eq!(key(&mut c, KeyCode::Char('a'), CTRL, t, true), None);
        assert_eq!(key(&mut c, KeyCode::Char(' '), NONE, t, true), Some((DEFAULT_KEY.to_string(), (3, 9))));
        // Used up; too late; another key between; no shell world.
        assert_eq!(key(&mut c, KeyCode::Char(' '), NONE, t, true), None);
        key(&mut c, KeyCode::Char('a'), CTRL, t, true);
        assert_eq!(key(&mut c, KeyCode::Char(' '), NONE, t + W, true), None);
        key(&mut c, KeyCode::Char('a'), CTRL, t, true);
        key(&mut c, KeyCode::Char('x'), NONE, t, true);
        assert_eq!(key(&mut c, KeyCode::Char(' '), NONE, t, true), None);
        key(&mut c, KeyCode::Char('a'), CTRL, t, false);
        assert_eq!(key(&mut c, KeyCode::Char(' '), NONE, t, false), None);
    }

    #[test]
    fn in_a_shell_the_first_key_is_held_and_never_lost() {
        let b = KeyBindings::defaults();
        let mut c = Cycle::default();
        let t = Instant::now();
        let ctrl_a = ShellKey { key: "a".into(), ctrl: true, ..Default::default() };
        let key = |c: &mut Cycle, code, mods, t| c.shell_step(&b, code, mods, t, W, || true);
        assert_eq!(key(&mut c, KeyCode::Char('a'), CTRL, t), (None, ShellStep::Hold));
        assert_eq!(key(&mut c, KeyCode::Char(' '), NONE, t), (None, ShellStep::Switch));
        assert_eq!(c.release(), None, "the shell never hears of it");
        // Another key: ^A first, then that key.
        key(&mut c, KeyCode::Char('a'), CTRL, t);
        assert_eq!(key(&mut c, KeyCode::Char('c'), NONE, t), (Some(ctrl_a.clone()), ShellStep::Pass));
        // ^A ^A: one goes, one is held.
        key(&mut c, KeyCode::Char('a'), CTRL, t);
        assert_eq!(key(&mut c, KeyCode::Char('a'), CTRL, t), (Some(ctrl_a.clone()), ShellStep::Hold));
        // Alone: once its window has passed.
        assert_eq!(c.release_due(t, W), None);
        assert_eq!(c.release_due(t + W, W), Some(ctrl_a));
        assert_eq!(c.due(W), None);
        // Nowhere to go: not held at all.
        assert_eq!(c.shell_step(&b, KeyCode::Char('a'), CTRL, t, W, || false), (None, ShellStep::Pass));
    }
}
