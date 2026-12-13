//! Grammar of a measurement's generator by name: `gen arm | fire | run | stop | list`.

use super::{ok, parse};
use ac2_cli::args::*;
use ac2_proto::units::Seconds;
use ac2_scene::unit_text::*;

#[test]
fn gen_arm_names_one_measurement() {
    let c = ok(&["gen", "arm", "main"]);
    let Cmd::Gen {
        cmd: GenCmd::Arm { meas },
    } = c.cmd
    else {
        panic!("{:?}", c.cmd)
    };
    assert_eq!(meas, MeasRef("main".into()));
    assert!(
        parse(&["gen", "arm"]).is_err(),
        "the measurement is required"
    );
    assert!(parse(&["gen", "arm", "a", "b"]).is_err(), "one measurement");
}

#[test]
fn gen_fire_holds_for_a_time_until_stopped_or_detached() {
    let c = ok(&["gen", "fire", "main", "--for", "10s"]);
    let Cmd::Gen {
        cmd: GenCmd::Fire { meas, hold },
    } = c.cmd
    else {
        panic!("{:?}", c.cmd)
    };
    assert_eq!(meas, MeasRef("main".into()));
    assert_eq!(hold.for_, Some(Time(Seconds(10.0))));
    assert!(!hold.until_stopped && !hold.detach);

    let c = ok(&["gen", "fire", "main"]);
    let Cmd::Gen {
        cmd: GenCmd::Fire { hold, .. },
    } = c.cmd
    else {
        panic!("{:?}", c.cmd)
    };
    assert!(hold.for_.is_none() && !hold.until_stopped && !hold.detach);

    let c = ok(&["gen", "fire", "main", "--detach", "--for", "2min"]);
    let Cmd::Gen {
        cmd: GenCmd::Fire { hold, .. },
    } = c.cmd
    else {
        panic!("{:?}", c.cmd)
    };
    assert!(hold.detach);
    assert_eq!(hold.for_, Some(Time(Seconds(120.0))));
    ok(&["gen", "fire", "main", "--detach"]);
    ok(&["gen", "fire", "main", "--until-stopped"]);
    assert!(parse(&["gen", "fire", "main", "--for", "1s", "--until-stopped"]).is_err());
    assert!(parse(&["gen", "fire", "main", "--detach", "--until-stopped"]).is_err());
    assert!(
        parse(&["gen", "fire", "main", "--force"]).is_err(),
        "no take-over"
    );
}

#[test]
fn gen_stop_names_none_or_several() {
    let c = ok(&["gen", "stop", "A", "B"]);
    let Cmd::Gen {
        cmd: GenCmd::Stop { meas },
    } = c.cmd
    else {
        panic!("{:?}", c.cmd)
    };
    assert_eq!(meas, vec![MeasRef("A".into()), MeasRef("B".into())]);
    assert!(matches!(
        ok(&["gen", "stop"]).cmd,
        Cmd::Gen { cmd: GenCmd::Stop { ref meas } } if meas.is_empty()
    ));
}

#[test]
fn gen_list_and_run() {
    let c = ok(&["gen", "list", "--json"]);
    assert!(c.json);
    assert!(matches!(c.cmd, Cmd::Gen { cmd: GenCmd::List }));
    assert!(matches!(
        ok(&["gen", "run", "main"]).cmd,
        Cmd::Gen { cmd: GenCmd::Run { ref meas } } if meas.0 == "main"
    ));
}
