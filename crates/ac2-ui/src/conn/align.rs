//! The band two curves overlap in, asked for the alignment dialog.

use ac2_proto::model::Operand;

use super::*;

/// Asks where the curves of `pair` overlap, beside the requests that follow.
pub(super) fn overlap(client: &Client, out: &Out, pair: (Operand, Operand)) {
    let (c, o) = (client.clone(), out.clone());
    tokio::spawn(async move {
        let (a, b) = pair;
        let result = c
            .call(Command::AlignOverlap { a, b })
            .await
            .and_then(
                |r| expect_body!("align.overlap", r, ReplyBody::AlignOverlap { band } => band),
            )
            .map_err(|e| e.to_string());
        o.send(ConnEvent::AlignOverlap { pair, result });
    });
}
