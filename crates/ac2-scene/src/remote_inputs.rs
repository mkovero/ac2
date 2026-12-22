//! The words of remote inputs on the app's Audio I/O, Calibration and Connection pages
//! (`docs/design/remote-inputs.md` §5): a remote input is named by its rig and that rig's
//! input, so the same input reads the same in the add dialog, its row, the channel pickers
//! and the toasts.

use ac2_proto::model::{
    MeasKind, REMOTE_BASE, RemoteInput, RemoteState, State, input_words, output_source, remote_slot,
};
use ac2_proto::units::RigId;

use crate::meter::InputRole;
use crate::pairing::PairRefusal;

/// The Audio I/O row that adds one.
pub const ADD: &str = "Add an input from another rig…";

/// The Audio I/O section the remote inputs are listed in, each under its rig's heading.
pub const SECTION: &str = "Inputs from other rigs";

/// The Connection page's section on the clocks and links to the remote rigs.
pub const BETWEEN_RIGS: &str = "Between rigs";

/// The Connection page's list of the rigs that may take this rig's inputs.
pub const ADMITTED: &str = "Rigs admitted to this rig";

/// The add dialog with no other rig held by the app.
pub const NO_OTHER_RIG: &str =
    "The app holds no other rig: add one first (Connection › Add a rig), then pick its input here.";

/// The add dialog on a rig without an open stream.
pub const NO_STREAM_HERE: &str =
    "Open this rig's audio I/O first (Enter on this page): a remote input joins its stream.";

pub use ac2_proto::model::remote_name;

/// The stream channels measurement kind `kind` names.
pub fn meas_channels(kind: &MeasKind) -> Vec<u16> {
    match kind {
        MeasKind::Spectrum { config } => vec![config.input],
        MeasKind::Rta { config } => vec![config.input],
        MeasKind::Spl { config } => vec![config.input],
        MeasKind::Transfer { config } => vec![config.reference_input, config.measurement_input],
        MeasKind::Sweep { config } => std::iter::once(config.reference_input)
            .chain(config.measurement_inputs.iter().copied())
            .collect(),
        MeasKind::Dynamics { config } => std::iter::once(config.reference_input)
            .chain(config.measurement_inputs.iter().copied())
            .collect(),
        MeasKind::LevelSteps { config } => std::iter::once(config.reference_input)
            .chain(config.measurement_inputs.iter().copied())
            .collect(),
        MeasKind::Math { .. } => Vec::new(),
    }
}

/// The slot of a new remote input: past every slot the stream has and every remote
/// channel a measurement names (`used`), so a slot is never given to another input while
/// a measurement may still name it.
pub fn next_slot(remote: &[RemoteInput], used: impl IntoIterator<Item = u16>) -> Option<u16> {
    let top = remote
        .iter()
        .map(|r| r.slot)
        .chain(used.into_iter().filter_map(remote_slot))
        .max();
    match top {
        None => Some(0),
        Some(s) => s.checked_add(1).filter(|&n| n < REMOTE_BASE),
    }
}

/// Why remote inputs got no slots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlotRefusal {
    /// The same input of the same rig was asked twice (its rig's name, its input).
    Twice(String, u16),
    /// Every slot is taken.
    Full,
}

/// Slots for the remote inputs `wanted` (rig, its name, its input zero-based), in the order
/// given. A measurement names a remote input by its slot. Over an open stream (`open`) an
/// input it already has keeps its slot whatever order it is asked in, and a new one takes a
/// slot no input of the stream and no measurement (`used`) holds. With no stream open
/// nothing says which input a slot was, so the slots go by position: the same list opens
/// the same inputs on the slots the measurements name.
pub fn assign_slots(
    open: Option<&[RemoteInput]>,
    used: impl IntoIterator<Item = u16>,
    wanted: &[(RigId, String, u16)],
) -> Result<Vec<RemoteInput>, SlotRefusal> {
    let mut taken: Vec<RemoteInput> = open.unwrap_or_default().to_vec();
    let used: Vec<u16> = used.into_iter().collect();
    let mut out: Vec<RemoteInput> = Vec::new();
    for (i, (rig, name, channel)) in wanted.iter().enumerate() {
        if out.iter().any(|x| x.rig == *rig && x.channel == *channel) {
            return Err(SlotRefusal::Twice(name.clone(), *channel));
        }
        let kept = open.map(|o| o.iter().find(|x| x.rig == *rig && x.channel == *channel));
        let slot = match kept {
            None => u16::try_from(i)
                .ok()
                .filter(|&s| s < REMOTE_BASE)
                .ok_or(SlotRefusal::Full)?,
            Some(Some(x)) => x.slot,
            Some(None) => {
                let s = next_slot(&taken, used.iter().copied()).ok_or(SlotRefusal::Full)?;
                taken.push(RemoteInput {
                    slot: s,
                    rig: *rig,
                    rig_name: name.clone(),
                    channel: *channel,
                });
                s
            }
        };
        out.push(RemoteInput {
            slot,
            rig: *rig,
            rig_name: name.clone(),
            channel: *channel,
        });
    }
    Ok(out)
}

/// Stream channels as the CLI names them: this rig's input by its 1-based number, another
/// rig's by that rig and its input (`ketunkolo in 1`), the words the CLI also accepts; an
/// output opened as a source by its output (`out 5`, `ketunkolo out 5`). A remote channel the stream no longer holds keeps its slot (`remote input 2`): its rig is
/// not known any more, and a bare number would read as this rig's input.
#[derive(Debug, Clone, Copy)]
pub struct StreamInputNames<'a> {
    remote: &'a [RemoteInput],
    live: Option<&'a RemoteState>,
}

impl<'a> StreamInputNames<'a> {
    /// Names among `remote`, a rig named as it answers in `live` when given.
    pub fn new(remote: &'a [RemoteInput], live: Option<&'a RemoteState>) -> Self {
        Self { remote, live }
    }

    /// Names in `s`'s open stream.
    pub fn of(s: &'a State) -> Self {
        let remote = s.stream.open.as_ref();
        Self::new(
            remote.map_or(&[], |o| o.config.remote_inputs.as_slice()),
            Some(&s.remote),
        )
    }

    /// Stream channel `ch`'s name.
    pub fn name(&self, ch: u16) -> String {
        let Some(slot) = remote_slot(ch) else {
            return match output_source(ch) {
                Some(n) => crate::meter::output_source_name(n),
                None => (u32::from(ch) + 1).to_string(),
            };
        };
        match self.remote.iter().find(|x| x.slot == slot) {
            Some(x) => {
                let rig = match self.live {
                    Some(r) => crate::between_rigs::rig_name(r, x),
                    None => x.rig_name.clone(),
                };
                remote_name(&rig, x.channel, None)
            }
            None => format!("remote input {}", u32::from(slot) + 1),
        }
    }

    /// Stream channel `ch` in a sentence: `input 3`, `out 5`, `pupu out 5`.
    pub fn words(&self, ch: u16) -> String {
        match remote_slot(ch) {
            Some(_) => self.name(ch),
            None => input_words(ch),
        }
    }

    /// Channels in a sentence: `input 1, 2`, `out 5`, `input 1, pupu in 2`.
    pub fn sentence(&self, chs: &[u16]) -> String {
        let Some((first, rest)) = chs.split_first() else {
            return String::new();
        };
        let mut s = self.words(*first);
        for c in rest {
            s.push_str(", ");
            s.push_str(&self.name(*c));
        }
        s
    }

    /// Why nothing reads `role`'s channel `ch` (`role` may be empty) from `source` (`the
    /// stream`, `the audio I/O`): `reference input 3 is not captured by the stream`,
    /// `measured pupu out 5 is not captured …`; for an output of this rig, the edit that
    /// captures it too, as `out5` is captured only when asked for.
    pub fn not_captured(&self, role: &str, ch: u16, source: &str) -> String {
        let name = self.words(ch);
        let gap = if role.is_empty() { "" } else { " " };
        let mut s = format!("{role}{gap}{name} is not captured by {source}");
        if let Some(n) = output_source(ch) {
            s.push_str(&format!(
                ": `ac2 stream edit --add-out-source {}` adds it",
                u32::from(n) + 1
            ));
        }
        s
    }

    /// Whether stream channel `ch` is an output opened as a source, this rig's or (through
    /// a remote slot) another rig's.
    pub fn is_output_source(&self, ch: u16) -> bool {
        match remote_slot(ch) {
            None => output_source(ch).is_some(),
            Some(slot) => self
                .remote
                .iter()
                .any(|x| x.slot == slot && output_source(x.channel).is_some()),
        }
    }

    /// Channels' names, comma-separated: `1,2,ketunkolo in 1`.
    pub fn list(&self, chs: &[u16]) -> String {
        chs.iter()
            .map(|c| self.name(*c))
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// An input of another rig as that rig's row says it, without the rig: `in 1 · mic MM1
/// 34804`, `in 3 · line capture_3`, `in 2`; an output that rig opened as a source by its
/// output alone, `out 5` (no capsule, no kind of its own to declare).
pub fn source_row(channel: u16, role: Option<InputRole>, name: Option<&str>) -> String {
    if let Some(n) = output_source(channel) {
        return crate::meter::output_source_name(n);
    }
    let mut s = format!("in {}", u32::from(channel) + 1);
    if let Some(r) = role {
        s.push_str(" · ");
        s.push_str(r.name());
    }
    if let Some(n) = name.map(str::trim).filter(|n| !n.is_empty()) {
        s.push_str(if role.is_some() { " " } else { " · " });
        s.push_str(n);
    }
    s
}

/// A row of the add dialog: `ketunkolo · in 1 · mic MM1 34804`, `… · added` when this
/// rig's stream has it already.
pub fn pick_row(rig: &str, row: &str, added: bool) -> String {
    if added {
        format!("{rig} · {row} · added")
    } else {
        format!("{rig} · {row}")
    }
}

/// Why rig `rig`'s inputs cannot be taken, as its heading in the add dialog says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceRefusal {
    /// The two rigs cannot be paired (taking an input pairs them).
    Pair(PairRefusal),
    /// It has no stream: nothing captured to give.
    NoStream,
    /// Its stream replays a recording: no device clock to pair with.
    Replaying,
}

/// The add dialog's line for a rig whose inputs cannot be taken.
pub fn source_refusal(rig: &str, why: &SourceRefusal) -> String {
    match why {
        SourceRefusal::Pair(PairRefusal::Asking) => format!("{rig}: asking…"),
        SourceRefusal::Pair(PairRefusal::LocalOnly) => format!(
            "{rig} serves only this computer: turn its network on (Settings › Connection) to \
             give its inputs"
        ),
        SourceRefusal::Pair(p) => crate::pairing::refusal(rig, p),
        SourceRefusal::NoStream => {
            format!("{rig} has no stream: open its audio I/O there first")
        }
        SourceRefusal::Replaying => format!("{rig} is replaying a recording"),
    }
}

/// The add dialog on a rig without a server key: it has none to show another rig until
/// its network is first turned on.
pub fn this_rig_local(rig: &str) -> String {
    format!("{rig} has no server key yet: turn its network on once (Settings › Connection)")
}

/// The add dialog while this rig has not answered `server.info` yet.
pub fn asking_this_rig(rig: &str) -> String {
    format!("asking {rig} for its key…")
}

/// Where a remote input's setup and calibration are made: on its own rig, against that
/// rig's device. Every client says it in these words.
pub fn set_on_rig(rig: &str) -> String {
    format!("set on {rig}")
}

/// A change on a remote input refused in the app, with where to go to make it.
pub fn set_on(rig: &str) -> String {
    format!(
        "{}: show {rig} (the rig drop-down) to change it",
        set_on_rig(rig)
    )
}

/// A remote stream channel the open stream does not carry: no rig's setup applies to it.
pub const NOT_IN_STREAM: &str = "not in the audio I/O";

/// What another rig says is on its input, as this rig's Calibration page shows it: that
/// rig's kind (`line`, `mic`) with its curve part (`curve 90°`, `no curve applied`), and
/// where it is set, since that rig calibrated it on its own device and only it can change
/// it. `rig`: `None` when the stream does not carry the channel. `heard`: this rig has that
/// rig's word on the input; until then nothing is claimed of it, not even the default mic
/// an undeclared input of this rig would be.
pub fn cal_page_kind(
    rig: Option<&str>,
    role: Option<InputRole>,
    curve: Option<&str>,
    heard: bool,
) -> String {
    let Some(rig) = rig else {
        return NOT_IN_STREAM.to_owned();
    };
    if !heard {
        return format!("not heard from {rig} yet");
    }
    let Some(r) = role else {
        return format!("not declared on {rig}");
    };
    match curve {
        Some(c) => format!("{} · {c} · {}", r.name(), set_on_rig(rig)),
        None => format!("{} · {}", r.name(), set_on_rig(rig)),
    }
}

/// The toast on rig `source` once it admitted rig `taker`.
pub fn admitted_toast(source: &str, taker: &str) -> String {
    format!("{source} admitted {taker}: it may take {source}'s inputs")
}

/// The toast once the stream reopened with remote input `name`.
pub fn added_toast(name: &str) -> String {
    format!("{name} added to the audio I/O")
}

/// The fault once the stream did not reopen with a remote input after its rig `paired`
/// was paired for it: the pairing is not undone, so it says the rig stays listed.
pub fn open_failed(e: &str, paired: Option<&str>) -> String {
    match paired {
        Some(rig) => format!("{e} ({rig} stays listed as paired)"),
        None => e.to_owned(),
    }
}

/// The first Delete on a remote input's row.
pub fn remove_confirm(name: &str) -> String {
    format!("Delete again removes {name} (the audio I/O reopens)")
}

/// The toast once the stream reopened without remote input `name`.
pub fn removed_toast(name: &str) -> String {
    format!("{name} removed from the audio I/O")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stream that did not reopen after its rig was paired says the pairing stays.
    #[test]
    fn a_failed_reopen_says_the_rig_stays_paired() {
        assert_eq!(
            open_failed("refused: rig-b runs 48 kHz", Some("rig-b")),
            "refused: rig-b runs 48 kHz (rig-b stays listed as paired)"
        );
        assert_eq!(open_failed("refused", None), "refused");
    }

    #[test]
    fn a_remote_input_is_named_by_its_rig_and_that_rigs_input() {
        assert_eq!(remote_name("ketunkolo", 0, None), "ketunkolo in 1");
        assert_eq!(
            remote_name("ketunkolo", 0, Some("MM1 34804")),
            "MM1 34804 · ketunkolo in 1"
        );
        let row = source_row(0, Some(InputRole::Mic), Some("MM1 34804"));
        assert_eq!(row, "in 1 · mic MM1 34804");
        assert_eq!(
            pick_row("ketunkolo", &row, false),
            "ketunkolo · in 1 · mic MM1 34804"
        );
        assert_eq!(source_row(1, None, None), "in 2");
        assert_eq!(source_row(2, None, Some("capture_3")), "in 3 · capture_3");
        assert!(pick_row("ketunkolo", "in 2", true).ends_with("· added"));
    }

    fn r(slot: u16) -> RemoteInput {
        RemoteInput {
            slot,
            rig: RigId(2),
            rig_name: "k".into(),
            channel: slot,
        }
    }

    #[test]
    fn a_slot_is_never_given_twice() {
        assert_eq!(next_slot(&[], []), Some(0));
        assert_eq!(next_slot(&[r(0), r(3)], []), Some(4));
        // A measurement still names slot 5's channel.
        assert_eq!(next_slot(&[r(0)], [1, REMOTE_BASE + 5]), Some(6));
    }

    #[test]
    fn a_reopen_keeps_each_inputs_slot_whatever_the_order() {
        let open = [r(0), r(1)];
        let want = |chs: &[u16]| {
            chs.iter()
                .map(|&c| (RigId(2), "k".to_owned(), c))
                .collect::<Vec<_>>()
        };
        let slots = |v: Vec<RemoteInput>| v.iter().map(|x| x.slot).collect::<Vec<_>>();
        let got = assign_slots(Some(&open), [], &want(&[1, 0])).map(slots);
        assert_eq!(got, Ok(vec![1, 0]));
        // A new input takes a slot past the stream's and the measurements'.
        let got = assign_slots(Some(&open), [REMOTE_BASE + 4], &want(&[7, 0])).map(slots);
        assert_eq!(got, Ok(vec![5, 0]));
        // Another rig's input 0 is another input.
        let other = [(RigId(3), "o".to_owned(), 0)];
        assert_eq!(
            assign_slots(Some(&open), [], &other).map(slots),
            Ok(vec![2])
        );
        // No stream open: by position, whatever a measurement names.
        let got = assign_slots(None, [REMOTE_BASE + 4], &want(&[7, 0])).map(slots);
        assert_eq!(got, Ok(vec![0, 1]));
        assert_eq!(
            assign_slots(None, [], &want(&[3, 3])),
            Err(SlotRefusal::Twice("k".into(), 3))
        );
        assert_eq!(
            assign_slots(Some(&open), [], &want(&[3, 3])),
            Err(SlotRefusal::Twice("k".into(), 3))
        );
    }

    #[test]
    fn stream_channels_are_named_as_the_cli_takes_them() {
        let remote = [RemoteInput {
            slot: 1,
            rig: ac2_proto::units::RigId(7),
            rig_name: "ketunkolo".into(),
            channel: 10,
        }];
        let n = StreamInputNames::new(&remote, None);
        assert_eq!(n.name(2), "3");
        assert_eq!(n.name(REMOTE_BASE + 1), "ketunkolo in 11");
        assert_eq!(n.name(REMOTE_BASE), "remote input 1");
        assert_eq!(n.list(&[0, REMOTE_BASE + 1]), "1,ketunkolo in 11");
    }

    #[test]
    fn an_output_source_is_named_by_its_output() {
        let remote = [RemoteInput {
            slot: 0,
            rig: ac2_proto::units::RigId(7),
            rig_name: "ketunkolo".into(),
            channel: ac2_proto::model::OUT_BASE + 4,
        }];
        let n = StreamInputNames::new(&remote, None);
        assert_eq!(n.name(ac2_proto::model::OUT_BASE), "out 1");
        assert_eq!(n.name(REMOTE_BASE), "ketunkolo out 5");
        assert_eq!(n.list(&[0, ac2_proto::model::OUT_BASE + 5]), "1,out 6");
        assert!(n.is_output_source(ac2_proto::model::OUT_BASE));
        assert!(n.is_output_source(REMOTE_BASE));
        assert!(!n.is_output_source(REMOTE_BASE + 1));
        assert!(!n.is_output_source(3));
        assert_eq!(
            source_row(
                ac2_proto::model::OUT_BASE + 4,
                Some(InputRole::Digital),
                None
            ),
            "out 5"
        );
        assert_eq!(
            pick_row(
                "ketunkolo",
                &source_row(ac2_proto::model::OUT_BASE + 4, None, None),
                false
            ),
            "ketunkolo · out 5"
        );
    }

    #[test]
    fn a_channel_not_captured_is_named_as_the_operator_names_it() {
        let table = [RemoteInput {
            slot: 1,
            rig: RigId(7),
            rig_name: "pupu".into(),
            channel: ac2_proto::model::OUT_BASE + 4,
        }];
        let names = StreamInputNames::new(&table, None);
        let says = |role: &str, ch| names.not_captured(role, ch, "the stream");
        let out5 = ac2_proto::model::OUT_BASE + 4;
        assert_eq!(
            names.sentence(&[0, 1, REMOTE_BASE + 1]),
            "input 1, 2, pupu out 5"
        );
        assert_eq!(names.sentence(&[out5]), "out 5");
        assert_eq!(
            says("reference", ac2_proto::model::OUT_BASE + 5),
            "reference out 6 is not captured by the stream: \
             `ac2 stream edit --add-out-source 6` adds it"
        );
        assert_eq!(
            says("measured", REMOTE_BASE + 1),
            "measured pupu out 5 is not captured by the stream"
        );
        assert_eq!(
            says("", REMOTE_BASE + 2),
            "remote input 3 is not captured by the stream"
        );
        assert_eq!(says("", 2), "input 3 is not captured by the stream");
    }

    #[test]
    fn refusals_say_why_and_what_to_do() {
        assert_eq!(
            source_refusal("ketunkolo", &SourceRefusal::Pair(PairRefusal::LocalOnly)),
            "ketunkolo serves only this computer: turn its network on (Settings › Connection) \
             to give its inputs"
        );
        assert!(set_on("ketunkolo").starts_with("set on ketunkolo"));
        assert!(this_rig_local("pupu").contains("turn its network on"));
    }

    #[test]
    fn the_calibration_page_reads_a_remote_input_as_its_rig_declares_it() {
        assert_eq!(
            cal_page_kind(Some("pupu"), Some(InputRole::Line), None, true),
            "line · set on pupu"
        );
        assert_eq!(
            cal_page_kind(Some("pupu"), Some(InputRole::Mic), Some("curve 90°"), true),
            "mic · curve 90° · set on pupu"
        );
        assert_eq!(
            cal_page_kind(Some("pupu"), None, None, true),
            "not declared on pupu"
        );
        assert_eq!(
            cal_page_kind(Some("pupu"), None, None, false),
            "not heard from pupu yet"
        );
        assert_eq!(cal_page_kind(None, None, None, true), NOT_IN_STREAM);
    }
}
