//! The right-click menu of a pane (or a picked Inputs row): the commands of its scope,
//! grouped by what they act on, each with the key that runs it there, so the menu teaches
//! the keys. Commands that work everywhere are not listed: they are not the pane's.

use crate::keys::{CommandId, Keymap, Scope};

/// A heading of the menu: what its commands act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Measurement,
    Delay,
    View,
    Cursor,
    Camera,
    Log,
    Dynamics,
    Levels,
    Walk,
}

impl Group {
    pub const ALL: [Group; 9] = [
        Group::Measurement,
        Group::Delay,
        Group::View,
        Group::Cursor,
        Group::Camera,
        Group::Log,
        Group::Dynamics,
        Group::Levels,
        Group::Walk,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Group::Measurement => "Measurement",
            Group::Delay => "Delay & alignment",
            Group::View => "View",
            Group::Cursor => "Cursor",
            Group::Camera => "Camera",
            Group::Log => "Leq log",
            Group::Dynamics => "Dynamics",
            Group::Levels => "Levels",
            Group::Walk => "Walk",
        }
    }
}

/// A run of near-identical commands (presets or steps of one setting) folded into a
/// submenu: flat, a transfer pane's menu would be taller than a laptop screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Average,
    Target,
    DelayStep,
    FinderBand,
    Legend,
    Smoothing,
    ColourMap,
}

impl Family {
    pub fn title(self) -> &'static str {
        match self {
            Family::Average => "Average",
            Family::Target => "Target curve",
            Family::DelayStep => "Delay steps",
            Family::FinderBand => "Finder band",
            Family::Legend => "Legend",
            Family::Smoothing => "Smoothing",
            Family::ColourMap => "Colour map",
        }
    }
}

/// Where a pane command sits in the menu; `None` for a command of no pane (global only).
/// A new pane command must be placed here: `every_pane_command_is_placed` fails until it is.
pub fn place(c: CommandId) -> Option<(Group, Option<Family>)> {
    use CommandId as C;
    let (g, f) = match c {
        C::ResetAverage
        | C::StartStop
        | C::EqEditor
        | C::Invert
        | C::Offset
        | C::PhaseReference
        | C::ResolutionCoarser
        | C::ResolutionFiner
        | C::SplTimeWeighting
        | C::SplWeighting
        | C::SineLock => (Group::Measurement, None),
        C::Average | C::AverageComplex | C::AverageCoherence => {
            (Group::Measurement, Some(Family::Average))
        }
        C::Target | C::TargetFile | C::TargetFlat | C::TargetTilt | C::TargetLoudness => {
            (Group::Measurement, Some(Family::Target))
        }
        C::InsertDelay
        | C::InsertStrongest
        | C::TypeDelay
        | C::TrackDelay
        | C::FinderObservation => (Group::Delay, None),
        C::DelayDown
        | C::DelayUp
        | C::DelayDownFine
        | C::DelayUpFine
        | C::NudgeEarlier
        | C::NudgeLater => (Group::Delay, Some(Family::DelayStep)),
        C::FinderAuto | C::FinderFull | C::FinderMid | C::FinderSub | C::FinderCustom => {
            (Group::Delay, Some(Family::FinderBand))
        }
        C::NextView
        | C::PrevView
        | C::PhaseView
        | C::CoherenceMask
        | C::CoherencePlacement
        | C::SpectrumStyle
        | C::Peaks
        | C::MinMax
        | C::SpectrographSpan
        | C::SplShowMeter
        | C::SplShowLeq
        | C::SplShowMeterLeq
        | C::SplShowBands
        | C::SplLeqStyle
        | C::SplLeqHistory
        | C::DistortionUnit
        | C::SweepIr
        | C::ReferenceHarmonics => (Group::View, None),
        C::LegendTopLeft
        | C::LegendTopRight
        | C::LegendBottomLeft
        | C::LegendBottomRight
        | C::LegendHide => (Group::View, Some(Family::Legend)),
        C::SmoothCoarser
        | C::SmoothFiner
        | C::SmoothOff
        | C::Smooth48
        | C::Smooth24
        | C::Smooth12
        | C::Smooth6
        | C::Smooth3 => (Group::View, Some(Family::Smoothing)),
        C::SpectrographColours
        | C::SpectrographViridis
        | C::SpectrographMagma
        | C::SpectrographInferno
        | C::SpectrographCividis
        | C::SpectrographGrey
        | C::SpectrographIce => (Group::View, Some(Family::ColourMap)),
        C::NextPeak
        | C::PrevPeak
        | C::NextNotch
        | C::PrevNotch
        | C::CursorMark
        | C::ClearMark
        | C::CursorLeft
        | C::CursorRight => (Group::Cursor, None),
        // Pan is global too: in the 3D view it moves the camera.
        C::PanLeft | C::PanRight | C::TiltUp | C::TiltDown | C::FewerSpikes | C::MoreSpikes => {
            (Group::Camera, None)
        }
        C::SplNewLog | C::SplLogExport | C::SplLogExportPrevious => (Group::Log, None),
        C::DynamicsLevelDown
        | C::DynamicsLevelUp
        | C::DynamicsShorter
        | C::DynamicsLonger
        | C::DynamicsMetricNext
        | C::DynamicsMetricPrev
        | C::DynamicsCycleA
        | C::DynamicsCycleB
        | C::DynamicsThd
        | C::DynamicsAllLevels => (Group::Dynamics, None),
        C::LevelsReset | C::LevelsResetAll => (Group::Levels, None),
        C::WalkCapture | C::WalkNext | C::WalkPrev | C::WalkRedo | C::WalkSkip | C::WalkSwap => {
            (Group::Walk, None)
        }
        _ => return None,
    };
    Some((g, f))
}

/// One command row: its title and the key that runs it in the menu's scope.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuEntry {
    pub command: CommandId,
    pub title: &'static str,
    pub key: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MenuItem {
    Entry(MenuEntry),
    Submenu {
        title: &'static str,
        entries: Vec<MenuEntry>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct MenuGroup {
    pub title: &'static str,
    pub items: Vec<MenuItem>,
}

/// The commands of `scope` in menu order (a submenu's members where it stands), for the
/// palette to list them in the same order. Empty for [`Scope::Global`]: no pane's own.
pub fn commands(scope: Scope) -> Vec<CommandId> {
    menu_with(scope, |c| MenuEntry {
        command: c,
        title: c.title(),
        key: None,
    })
    .into_iter()
    .flat_map(|g| g.items)
    .flat_map(|i| match i {
        MenuItem::Entry(e) => vec![e.command],
        MenuItem::Submenu { entries, .. } => entries.into_iter().map(|e| e.command).collect(),
    })
    .collect()
}

/// The menu of `scope`: its commands grouped, in table order within a group, a family at
/// its first member's place. Keys as `keymap` binds them with `scope` active.
pub fn menu(keymap: &Keymap, scope: Scope) -> Vec<MenuGroup> {
    menu_with(scope, |c| MenuEntry {
        command: c,
        title: c.title(),
        key: keymap.label(c, scope),
    })
}

fn menu_with(scope: Scope, entry: impl Fn(CommandId) -> MenuEntry) -> Vec<MenuGroup> {
    if scope == Scope::Global {
        return Vec::new();
    }
    let mut groups = Vec::new();
    for g in Group::ALL {
        let mut items: Vec<MenuItem> = Vec::new();
        for &c in CommandId::ALL
            .iter()
            .filter(|c| c.scopes().contains(&scope))
        {
            let Some((cg, family)) = place(c) else {
                continue;
            };
            if cg != g {
                continue;
            }
            let e = entry(c);
            match family {
                None => items.push(MenuItem::Entry(e)),
                Some(f) => {
                    let title = f.title();
                    let open = items.iter_mut().find_map(|i| match i {
                        MenuItem::Submenu { title: t, entries } if *t == title => Some(entries),
                        _ => None,
                    });
                    match open {
                        Some(entries) => entries.push(e),
                        None => items.push(MenuItem::Submenu {
                            title,
                            entries: vec![e],
                        }),
                    }
                }
            }
        }
        if !items.is_empty() {
            groups.push(MenuGroup {
                title: g.title(),
                items,
            });
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(groups: &[MenuGroup]) -> Vec<MenuEntry> {
        groups
            .iter()
            .flat_map(|g| &g.items)
            .flat_map(|i| match i {
                MenuItem::Entry(e) => vec![e.clone()],
                MenuItem::Submenu { entries, .. } => entries.clone(),
            })
            .collect()
    }

    /// Every command with a pane scope has a place; a global-only command has none.
    #[test]
    fn every_pane_command_is_placed() {
        for &c in CommandId::ALL {
            let pane = c.scopes().iter().any(|s| *s != Scope::Global);
            assert_eq!(place(c).is_some(), pane, "{c:?}");
        }
    }

    /// Each scope's menu holds each of its commands exactly once, and nothing else.
    #[test]
    fn every_scope_lists_its_commands_once() {
        let k = Keymap::default();
        for s in Scope::ALL.into_iter().filter(|s| *s != Scope::Global) {
            let got: Vec<CommandId> = entries(&menu(&k, s)).iter().map(|e| e.command).collect();
            for &c in CommandId::ALL {
                let n = got.iter().filter(|x| **x == c).count();
                let want = usize::from(c.scopes().contains(&s));
                assert_eq!(n, want, "{c:?} in {s:?}");
            }
            assert_eq!(got, commands(s), "{s:?}");
            assert!(!got.is_empty(), "{s:?} has no commands");
        }
    }

    /// The menu is no place for the global commands: it lists none, and has nothing for
    /// the global scope (the UI then offers "All commands…" alone).
    #[test]
    fn global_commands_never() {
        let k = Keymap::default();
        assert!(menu(&k, Scope::Global).is_empty());
        assert!(commands(Scope::Global).is_empty());
        for s in Scope::ALL {
            for e in entries(&menu(&k, s)) {
                assert_ne!(e.command.scopes(), &[Scope::Global], "{e:?} in {s:?}");
            }
        }
    }

    #[test]
    fn keys_are_the_keymaps() {
        let k = Keymap::default();
        for s in Scope::ALL {
            for e in entries(&menu(&k, s)) {
                assert_eq!(e.key, k.label(e.command, s), "{e:?} in {s:?}");
                assert_eq!(e.title, e.command.title());
            }
        }
        let t = entries(&menu(&k, Scope::Transfer));
        let key = |c| {
            t.iter()
                .find(|e| e.command == c)
                .and_then(|e| e.key.clone())
        };
        assert_eq!(key(CommandId::InsertDelay), Some("X".into()));
    }

    #[test]
    fn inputs_lists_its_resets() {
        let k = Keymap::default();
        let g = menu(&k, Scope::Inputs);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].title, "Levels");
        let got: Vec<CommandId> = entries(&g).iter().map(|e| e.command).collect();
        assert_eq!(
            got,
            [CommandId::LevelsReset, CommandId::LevelsResetAll],
            "{g:?}"
        );
    }

    /// Families of presets are a submenu each, never a flat run.
    #[test]
    fn families_are_submenus() {
        let k = Keymap::default();
        let subs = |s| -> Vec<&'static str> {
            menu(&k, s)
                .into_iter()
                .flat_map(|g| g.items)
                .filter_map(|i| match i {
                    MenuItem::Submenu { title, .. } => Some(title),
                    MenuItem::Entry(_) => None,
                })
                .collect()
        };
        assert_eq!(
            subs(Scope::Transfer),
            [
                "Target curve",
                "Average",
                "Delay steps",
                "Finder band",
                "Legend",
                "Smoothing"
            ]
        );
        assert_eq!(subs(Scope::Spectrum), ["Legend", "Smoothing", "Colour map"]);
        assert_eq!(subs(Scope::Ir), ["Delay steps", "Finder band", "Legend"]);
        // Every pane with a legend plate places it the same way.
        assert_eq!(subs(Scope::Dynamics), ["Legend"]);
    }
}
