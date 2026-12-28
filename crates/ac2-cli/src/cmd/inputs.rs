//! Typed inputs to stream channels: another rig's input is named (`ketunkolo:2`) and
//! resolved against the open stream's remote inputs before a command is sent, since its
//! stream channel depends on the slot the stream gave it.

use ac2_client::Client;
use ac2_proto::model::{RemoteInput, State, rig_as_typed};
use ac2_scene::between_rigs as br;
use ac2_scene::remote_inputs::StreamInputNames;
use ac2_scene::unit_text::{InputChannel, InputChannels};

use crate::CliError;

/// The stream channel of `rig`'s input `channel` (zero-based) among `remote`, the open
/// stream's remote inputs (`None`: no stream open). A rig matches by the name the stream
/// keeps for it or the name it answers to now, whatever the case and spacing.
pub(crate) fn remote_channel(
    remote: Option<&[RemoteInput]>,
    live: &ac2_proto::model::RemoteState,
    rig: &str,
    channel: u16,
) -> Result<u16, CliError> {
    let asked = InputChannel::Remote {
        rig: rig.to_owned(),
        channel,
    };
    let Some(remote) = remote else {
        return Err(CliError::Usage(format!(
            "{asked}: no audio I/O is open, so there is no remote input to name"
        )));
    };
    // The parser joins a name's words with one space; a stored name may be spaced otherwise.
    let words = |n: &str| n.split_whitespace().collect::<Vec<_>>().join(" ");
    let want = words(rig);
    let same = |n: &str| words(n).eq_ignore_ascii_case(&want);
    let found: Vec<&RemoteInput> = remote
        .iter()
        .filter(|x| x.channel == channel && (same(&x.rig_name) || same(&br::rig_name(live, x))))
        .collect();
    match found.as_slice() {
        [x] => Ok(x.stream_channel()),
        [] => {
            let here = if remote.is_empty() {
                "the stream has no remote inputs".to_owned()
            } else {
                let names: Vec<String> = remote
                    .iter()
                    .map(|x| {
                        let at = match ac2_proto::model::output_source(x.channel) {
                            Some(n) => format!("out{}", u32::from(n) + 1),
                            None => (u32::from(x.channel) + 1).to_string(),
                        };
                        let rig = br::rig_name(live, x);
                        format!("{}:{at}", rig_as_typed(&rig))
                    })
                    .collect();
                format!("remote inputs here: {}", names.join(", "))
            };
            Err(CliError::Usage(format!(
                "{asked} is not an input of the open stream; {here}"
            )))
        }
        _ => Err(CliError::Usage(format!(
            "{asked} is ambiguous: {} remote inputs of the stream match it",
            found.len()
        ))),
    }
}

/// The daemon's state when `needed`: only a named remote input needs the stream to
/// resolve, so a command naming this rig's inputs alone costs no extra call.
pub(crate) async fn state_if(c: &Client, needed: bool) -> Result<Option<State>, CliError> {
    match needed {
        true => super::state(c).await.map(Some),
        false => Ok(None),
    }
}

/// Whether any of `cs` is another rig's input.
pub(crate) fn any_remote<'a>(cs: impl IntoIterator<Item = &'a InputChannel>) -> bool {
    cs.into_iter()
        .any(|c| matches!(c, InputChannel::Remote { .. }))
}

/// Input `c`'s stream channel; another rig's input among the open stream of `st` (fetched
/// by [`state_if`]; `None` when no input named is remote).
pub(crate) fn resolve(c: &InputChannel, st: Option<&State>) -> Result<u16, CliError> {
    match c {
        InputChannel::Local(n) => Ok(*n),
        InputChannel::Output(n) => Ok(ac2_proto::model::OUT_BASE + n),
        InputChannel::Remote { rig, channel } => {
            let remote = st
                .and_then(|s| s.stream.open.as_ref())
                .map(|o| o.config.remote_inputs.as_slice());
            let live = st.map(|s| &s.remote);
            remote_channel(
                remote,
                live.unwrap_or(&ac2_proto::model::RemoteState::default()),
                rig,
                *channel,
            )
        }
    }
}

/// A list's stream channels, in order.
pub(crate) fn resolve_list(cs: &InputChannels, st: Option<&State>) -> Result<Vec<u16>, CliError> {
    cs.0.iter().map(|c| resolve(c, st)).collect()
}

/// The daemon's state when any of the stream channels `chs` is another rig's input: only
/// that needs the stream to be named, so output naming this rig's inputs alone costs no
/// extra call.
pub(crate) async fn state_naming(
    c: &Client,
    chs: impl IntoIterator<Item = u16>,
) -> Result<Option<State>, CliError> {
    let remote = chs
        .into_iter()
        .any(|ch| ac2_proto::model::remote_slot(ch).is_some());
    state_if(c, remote).await
}

/// The state a measurement's line is read against: its inputs' names ([`state_naming`]), and
/// for a running one whether the stream's audio runs.
pub(crate) async fn state_naming_meas(
    c: &Client,
    m: &ac2_proto::model::Measurement,
) -> Result<Option<State>, CliError> {
    if m.running {
        return state_if(c, true).await;
    }
    state_naming(c, ac2_scene::remote_inputs::meas_channels(&m.config.kind)).await
}

/// The names of `st`'s stream channels; without a state, this rig's inputs alone are named.
pub(crate) fn names(st: Option<&State>) -> StreamInputNames<'_> {
    match st {
        Some(s) => StreamInputNames::of(s),
        None => StreamInputNames::new(&[], None),
    }
}

#[cfg(test)]
mod tests {
    use ac2_proto::model::{REMOTE_BASE, RemoteState};
    use ac2_proto::units::RigId;

    use super::*;

    fn input(slot: u16, rig: u64, name: &str, channel: u16) -> RemoteInput {
        RemoteInput {
            slot,
            rig: RigId(rig),
            rig_name: name.into(),
            channel,
        }
    }

    fn usage(r: Result<u16, CliError>) -> String {
        match r {
            Err(CliError::Usage(m)) => m,
            other => panic!("expected a usage error, got {other:?}"),
        }
    }

    #[test]
    fn a_remote_input_resolves_by_rig_name_and_its_input() {
        let live = RemoteState::default();
        let remote = [input(0, 2, "ac2pi-0ab1c6", 0), input(1, 3, "ketunkolo", 10)];
        let r = |rig, ch| remote_channel(Some(&remote), &live, rig, ch);
        assert_eq!(r("ketunkolo", 10).ok(), Some(REMOTE_BASE + 1));
        assert_eq!(r("KETUNKOLO", 10).ok(), Some(REMOTE_BASE + 1));
        let spaced = [input(0, 4, "front  of\thouse ", 0)];
        let got = remote_channel(Some(&spaced), &live, "Front of house", 0);
        assert_eq!(got.ok(), Some(REMOTE_BASE));
        assert_eq!(
            usage(r("ketunkolo", 1)),
            "ketunkolo in 2 is not an input of the open stream; remote inputs here: \
             ac2pi-0ab1c6:1, ketunkolo:11"
        );
        assert!(usage(r("pupu", 10)).contains("remote inputs here: ac2pi-0ab1c6:1"));
        // Listed as it is typed, so a name copied from the line resolves.
        let quoted = [input(0, 5, "out2 rack", 0)];
        assert!(
            usage(remote_channel(Some(&quoted), &live, "pupu", 0))
                .ends_with("remote inputs here: \"out2 rack\":1")
        );
        assert!(usage(remote_channel(None, &live, "ketunkolo", 10)).contains("no audio I/O"));
        assert!(
            usage(remote_channel(Some(&[]), &live, "ketunkolo", 10)).contains("no remote inputs")
        );
        let twice = [input(0, 2, "k", 0), input(1, 3, "k", 0)];
        assert!(usage(remote_channel(Some(&twice), &live, "k", 0)).contains("ambiguous"));
    }
}
