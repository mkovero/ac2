//! Remote inputs from the CLI: admit another rig (`auth admit-rig`), pair with one
//! (`auth peer-add` / `peer-remove`), state a shared sample clock with one
//! (`auth peer-shared-clock`), and the remote inputs of `stream open --remote-in`.

use ac2_client::endpoint::{Endpoints, RemoteAddr};
use ac2_proto::Command;
use ac2_proto::model::{RemoteInput, RigPeer, State};
use ac2_proto::units::RigId;
use ac2_scene::remote_inputs::SlotRefusal;
use ac2_zmq::PublicKey;
use serde_json::json;

use super::connect;
use crate::CliError;
use crate::args::{Cli, RemoteIn};
use crate::output::Out;

fn rig_id(s: &str) -> Result<RigId, CliError> {
    u64::from_str_radix(s.trim(), 16)
        .map(RigId)
        .map_err(|_| CliError::Usage(format!("--rig-id {s:?}: expected 16 hex digits")))
}

fn key(s: &str) -> Result<String, CliError> {
    let s = s.trim();
    PublicKey::from_z85(s)
        .map(|_| s.to_owned())
        .map_err(|_| CliError::Usage("--key: not a 40-character Z85 CURVE public key".into()))
}

/// `auth admit-rig`.
pub(crate) async fn admit_rig(
    cli: &Cli,
    name: &str,
    k: &str,
    id: &str,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    let cmd = Command::AuthAdmitRig {
        key: key(k)?,
        rig_id: rig_id(id)?,
        name: name.to_owned(),
    };
    let c = connect(cli, false).await?;
    c.call(cmd).await?;
    out.emit(&json!({ "admitted": name, "rig_id": id }), || {
        format!("admitted rig {name} ({id}): it may take this rig's inputs")
    })?;
    Ok(())
}

/// `auth peer-add`.
pub(crate) async fn peer_add(
    cli: &Cli,
    name: &str,
    id: &str,
    at: &RemoteAddr,
    k: &str,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    let ep = Endpoints::remote(at);
    let peer = RigPeer {
        rig: rig_id(id)?,
        name: name.to_owned(),
        ctrl: ep.ctrl,
        key: key(k)?,
        shared_clock: false,
    };
    let c = connect(cli, false).await?;
    c.call(Command::RigPair { peer: peer.clone() }).await?;
    out.emit(&peer, || {
        format!(
            "paired with {name} at {}: admit this rig there (`ac2 auth admit-rig`)",
            peer.ctrl
        )
    })?;
    Ok(())
}

/// `auth peer-remove`.
pub(crate) async fn peer_remove(cli: &Cli, name: &str, out: &mut Out<'_>) -> Result<(), CliError> {
    let c = connect(cli, false).await?;
    // Named by the operator, removed by its identity: the daemon drops that entry only.
    let Some(rig) = super::state(&c)
        .await?
        .remote
        .peers
        .into_iter()
        .find(|p| p.name == name)
        .map(|p| p.rig)
    else {
        return Err(CliError::Usage(format!("not paired with {name:?}")));
    };
    c.call(Command::RigUnpair { rig_id: rig }).await?;
    out.emit(&json!({ "removed": name }), || {
        format!("unpaired from {name}")
    })?;
    Ok(())
}

/// `auth peer-shared-clock`.
pub(crate) async fn peer_shared_clock(
    cli: &Cli,
    name: &str,
    shared: bool,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    let c = connect(cli, false).await?;
    // Named by the operator, set by its identity, as unpairing is.
    let Some(rig) = super::state(&c)
        .await?
        .remote
        .peers
        .into_iter()
        .find(|p| p.name == name)
        .map(|p| p.rig)
    else {
        return Err(CliError::Usage(format!("not paired with {name:?}")));
    };
    c.call(Command::RigSharedClock {
        rig_id: rig,
        shared,
    })
    .await?;
    out.emit(&json!({ "rig": name, "shared_clock": shared }), || {
        if shared {
            format!(
                "{name}: {} — its timing is not measured",
                ac2_scene::between_rigs::SHARED_CLOCK
            )
        } else {
            format!("{name}: clock measured again")
        }
    })?;
    Ok(())
}

/// The remote inputs of `--remote-in`, each against a paired rig, on slots as
/// [`ac2_scene::remote_inputs::assign_slots`] gives them: kept over an open stream, by
/// position with none open.
pub(crate) fn remote_inputs(st: &State, args: &[RemoteIn]) -> Result<Vec<RemoteInput>, CliError> {
    let wanted = args
        .iter()
        .map(|a| paired(st, a))
        .collect::<Result<Vec<_>, CliError>>()?;
    slots(st, &wanted)
}

/// `a` as a paired rig's input: the rig's identity, its name and the input zero-based.
pub(crate) fn paired(st: &State, a: &RemoteIn) -> Result<(RigId, String, u16), CliError> {
    let peer = st
        .remote
        .peers
        .iter()
        .find(|p| p.name == a.rig)
        .ok_or_else(|| {
            CliError::Usage(format!(
                "--remote-in {}: not paired with {:?} (`ac2 auth peer-add`)",
                a.rig, a.rig
            ))
        })?;
    Ok((peer.rig, peer.name.clone(), a.input.0))
}

/// Slots for `wanted` as [`ac2_scene::remote_inputs::assign_slots`] gives them over the
/// stream open in `st`.
pub(crate) fn slots(
    st: &State,
    wanted: &[(RigId, String, u16)],
) -> Result<Vec<RemoteInput>, CliError> {
    let open = st
        .stream
        .open
        .as_ref()
        .map(|o| o.config.remote_inputs.as_slice());
    let used = st
        .measurements
        .iter()
        .flat_map(|m| ac2_scene::remote_inputs::meas_channels(&m.config.kind));
    ac2_scene::remote_inputs::assign_slots(open, used, wanted).map_err(|e| match e {
        SlotRefusal::Twice(rig, ch) => CliError::Usage(format!(
            "--remote-in {rig}:{} is given twice",
            u32::from(ch) + 1
        )),
        SlotRefusal::Full => CliError::Usage("too many remote inputs".into()),
    })
}
