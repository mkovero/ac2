//! The history of an SPL meter's Leq windows or of one of its band windows, as the daemon
//! rebuilds it from the meter's log.

use super::*;
use ac2_proto::SplBandHistoryGetArgs;

/// Sends a history request `r`; its answer comes as the event named after it.
pub(super) fn fetch(client: &Client, out: &Out, r: Request) {
    let (c, o) = (client.clone(), out.clone());
    tokio::spawn(async move {
        let leq = async |meas, span| {
            c.call(Command::SplHistoryGet { meas, span })
                .await
                .and_then(|r| expect_body!("spl.history_get", r, ReplyBody::SplHistory(h) => h))
                .map_err(|e| e.to_string())
        };
        match r {
            Request::LeqBackfill { meas, ask } => {
                let span = HistorySpan::Newest {
                    seconds: ac2_scene::leq::HISTORY_S as u32,
                };
                let result = leq(meas, span).await;
                o.send(ConnEvent::LeqBackfill { meas, ask, result });
            }
            Request::LeqSpan {
                meas,
                from,
                to,
                step_s,
                ask,
            } => {
                let result = leq(meas, HistorySpan::Range { from, to, step_s }).await;
                o.send(ConnEvent::LeqSpan { meas, ask, result });
            }
            Request::BandHistory {
                meas,
                window,
                span,
                ask,
            } => {
                let result = c
                    .call(Command::SplBandHistoryGet(SplBandHistoryGetArgs {
                        meas,
                        windows: vec![window],
                        span,
                    }))
                    .await
                    .and_then(|r| {
                        expect_body!("spl.band_history_get", r, ReplyBody::SplBandHistory(h) => h)
                    })
                    .map_err(|e| e.to_string());
                o.send(ConnEvent::BandHistory {
                    meas,
                    window,
                    ask,
                    result,
                });
            }
            _ => {}
        }
    });
}

/// Answers a history request made while no daemon is connected.
pub(super) fn not_connected(out: &Out, r: Request) {
    let no = || "not connected".to_owned();
    match r {
        // Asked again once connected: the history follows the daemon's log.
        Request::LeqBackfill { .. } => {}
        Request::LeqSpan { meas, ask, .. } => out.send(ConnEvent::LeqSpan {
            meas,
            ask,
            result: Err(no()),
        }),
        Request::BandHistory {
            meas, window, ask, ..
        } => out.send(ConnEvent::BandHistory {
            meas,
            window,
            ask,
            result: Err(no()),
        }),
        _ => {}
    }
}
