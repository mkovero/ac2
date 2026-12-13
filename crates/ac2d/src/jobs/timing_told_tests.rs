//! The told-once line, on hand-made Lost and lock calls.

use ac2_proto::model::LoopbackRoute;

use super::{LoopbackTold, Told};

#[test]
fn nothing_returning_is_told_once_however_often_the_search_gives_up() {
    let mut told = LoopbackTold::default();
    assert_eq!(told.lost(), Some(Told::NothingReturns));
    for _ in 0..450 {
        assert_eq!(told.lost(), None);
    }
}

#[test]
fn a_loss_after_a_lock_is_told_each_time() {
    let mut told = LoopbackTold::default();
    assert_eq!(told.lost(), Some(Told::NothingReturns));
    told.locked();
    assert_eq!(told.lost(), Some(Told::TimingLost));
    assert_eq!(told.lost(), Some(Told::TimingLost));
}

#[test]
fn the_line_names_the_route_one_based() {
    let route = LoopbackRoute {
        output: 4,
        input: 6,
    };
    assert_eq!(
        Told::NothingReturns.line(route),
        "loopback: nothing returns on input 7 from output 5 since the stream opened \
         (is it cabled?)"
    );
    assert_eq!(Told::TimingLost.line(route), "loopback timing lost");
}
