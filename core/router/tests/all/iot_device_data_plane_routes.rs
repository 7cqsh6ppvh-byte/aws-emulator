// SPDX-License-Identifier: CC0-1.0

//! WHO the IoT data plane's REST routes are served to at the address the control plane
//! publishes for the account's data endpoint.
//!
//! The rule under test: that address serves this plane's API — the same operations, in the
//! same protocol, with the same merge-and-version semantics — to a caller this emulator
//! verified, wherever the caller reached it. A client built from the published endpoint
//! address therefore writes and reads a shadow there exactly as one built from this
//! emulator's own API address does.
//!
//! It needs the WHOLE router: the address is published by the IoT control plane's
//! `DescribeEndpoint` (the call that opens the socket), and the shadow routes are the IoT
//! data plane's.

use serde_json::{json, Value};

use crate::iot_shadow_reserved_topic_push::{call, discover, on_the_emulator};

/// The shadow of one thing, written and read at the published address.
const THING_NAME: &str = "data-endpoint-device";

/// A shadow write and a read at the published data endpoint answer the merged document and
/// the version the shadow reached, as they do at the emulator's own API address.
#[test]
fn the_published_data_endpoint_serves_this_planes_routes() {
    on_the_emulator("iot-data-endpoint-routes", |router, runtime| {
        runtime.block_on(async {
            // The call that publishes the account's data endpoint, which is also the one
            // that opens its socket.
            let authority = discover(&router).await;
            let shadow = format!("https://{authority}/things/{THING_NAME}/shadow?name=settings");

            let document = json!({ "state": { "desired": { "interval": 30 } } });
            let (status, rendered) = call(
                &router,
                "POST",
                &shadow,
                "iotdata",
                serde_json::to_vec(&document).expect("the document serializes"),
            )
            .await;
            assert_eq!(
                status, 200,
                "a shadow write must be served at the published address, got {status} with \
                 {rendered}"
            );
            let merged: Value = serde_json::from_str(&rendered).unwrap_or(Value::Null);
            assert_eq!(
                (
                    merged
                        .get("state")
                        .and_then(|state| state.get("desired"))
                        .and_then(|desired| desired.get("interval"))
                        .and_then(Value::as_i64),
                    merged.get("version").and_then(Value::as_i64),
                ),
                (Some(30), Some(1)),
                "the write must answer the merged document and the version it reached, got \
                 {rendered}"
            );

            // The read answers the document the write left, and a SECOND write merges into
            // it and carries the version forward — the semantics this plane exists for,
            // observable at the address a client was handed.
            let (status, rendered) = call(&router, "GET", &shadow, "iotdata", Vec::new()).await;
            let read: Value = serde_json::from_str(&rendered).unwrap_or(Value::Null);
            assert_eq!(
                (
                    status,
                    read.get("state")
                        .and_then(|state| state.get("desired"))
                        .and_then(|desired| desired.get("interval"))
                        .and_then(Value::as_i64),
                    read.get("version").and_then(Value::as_i64),
                ),
                (200, Some(30), Some(1)),
                "the read must answer the document the write left, got {status} with {rendered}"
            );
            let second = json!({ "state": { "desired": { "mode": "eco" } } });
            let (status, rendered) = call(
                &router,
                "POST",
                &shadow,
                "iotdata",
                serde_json::to_vec(&second).expect("the document serializes"),
            )
            .await;
            let acknowledged: Value = serde_json::from_str(&rendered).unwrap_or(Value::Null);
            let desired = acknowledged
                .get("state")
                .and_then(|state| state.get("desired"));
            assert_eq!(
                (
                    status,
                    desired
                        .and_then(|desired| desired.get("mode"))
                        .and_then(Value::as_str),
                    acknowledged.get("version").and_then(Value::as_i64),
                ),
                (200, Some("eco"), Some(2)),
                "a second write must be acknowledged with what it wrote at the version it \
                 consumed, got {status} with {rendered}"
            );
            // …and the document it merged into is what the next read is answered with.
            let (status, rendered) = call(&router, "GET", &shadow, "iotdata", Vec::new()).await;
            let merged: Value = serde_json::from_str(&rendered).unwrap_or(Value::Null);
            let desired = merged.get("state").and_then(|state| state.get("desired"));
            assert_eq!(
                (
                    status,
                    desired
                        .and_then(|desired| desired.get("interval"))
                        .and_then(Value::as_i64),
                    desired
                        .and_then(|desired| desired.get("mode"))
                        .and_then(Value::as_str),
                    merged.get("version").and_then(Value::as_i64),
                ),
                (200, Some(30), Some("eco"), Some(2)),
                "a second write must merge into the document and version it, got {status} with \
                 {rendered}"
            );
        });
    });
}
