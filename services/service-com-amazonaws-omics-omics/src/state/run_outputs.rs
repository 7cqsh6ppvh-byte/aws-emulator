// SPDX-License-Identifier: CC0-1.0

//! The WRITE a completed run makes into the object store, and what it establishes.
//!
//! A run's outputs live where the run says they live: under the `runOutputUri` the start
//! derived for it ([`super::run_output_uri`]). So a run this emulator carried out to
//! `COMPLETED` ([`super::workflow_execution`]) leaves the objects its performance produced
//! THERE — written through the in-process Amazon S3 client this workspace builds once
//! ([`::service_common::s3_client`]), so the objects are held by the service that owns them
//! and a client reads them back through that service's own API.
//!
//! The write is OWED from the instant the run's completion fell due, whether or not anybody
//! polled, and it is made by the run's own reader before it reports the run terminal — the
//! same place every other owed write of this workspace is made. The store is not held across
//! the call into the service that owns the bucket.
//!
//! What the store answers does NOT re-grade the run: the run's status is what its WORK came
//! to in this process, and whether the bucket a caller named exists in this assembly is a
//! fact about another service. A store that ANSWERS — it took the objects, or it refused
//! them — settles the write either way, and a refusal is logged; a call NOTHING answered (no
//! object store is mounted here) establishes nothing, so the write is left owed and the next
//! read of the run makes it.

use smithy_server_runtime::EmbeddedEmulator;

/// The media type the outputs document is stored with: it is a JSON document, and a client
/// reads it straight off the location the run reports.
const OUTPUTS_CONTENT_TYPE: &str = "application/json";

/// Make the write the run `run_id` owes, when the clock has completed it.
///
/// A run that owes no write — one still in flight, one that did not complete, one whose
/// objects are already stored — is left exactly as it was found.
pub async fn deliver_run_outputs<Eng: Send + Sync + 'static>(
    engine: &Eng,
    callback: &EmbeddedEmulator,
    region: &str,
    run_id: &str,
) {
    let Some(state) = super::service_state(engine) else {
        return;
    };
    let owed = {
        let store = state.lock();
        store
            .run(run_id)
            .filter(|run| super::is_terminal_run_status(&run.status))
            .filter(|run| run.execution.completed() && !run.execution.outputs_delivered)
            .and_then(|run| {
                let (bucket, prefix) =
                    ::service_common::s3_uri::object_address(&run.run_output_uri)?;
                Some((bucket, prefix, run.execution.outputs.clone()))
            })
    };
    let Some((bucket, prefix, outputs)) = owed else {
        return;
    };
    let answered = write_objects(callback, region, &bucket, &prefix, &outputs).await;
    if answered.is_none() {
        return;
    }
    let mut store = state.lock();
    if let Some(run) = store.run_mut(run_id) {
        run.execution.outputs_delivered = true;
    }
}

/// Write each output object under `prefix` in `bucket`, and report what the store answered.
///
/// `Some(true)` when it took every object, `Some(false)` when it ANSWERED a refusal of one,
/// and `None` when nothing answered the write at all.
async fn write_objects(
    callback: &EmbeddedEmulator,
    region: &str,
    bucket: &str,
    prefix: &str,
    outputs: &[(String, Vec<u8>)],
) -> Option<bool> {
    use ::aws_smithy_types::error::metadata::ProvideErrorMetadata;

    let client = ::service_common::s3_client::s3_client(callback, region);
    for (name, document) in outputs {
        let key = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{}/{name}", prefix.trim_end_matches('/'))
        };
        let written = client
            .put_object()
            .bucket(bucket)
            .key(&key)
            .content_type(OUTPUTS_CONTENT_TYPE)
            .body(::aws_sdk_s3::primitives::ByteStream::from(document.clone()))
            .send()
            .await;
        match written {
            Ok(_) => {}
            Err(error) => match error.code() {
                Some(code) => {
                    ::tracing::warn!(
                        bucket = %bucket,
                        key = %key,
                        code = %code,
                        "a completed run's outputs were refused by the emulator's Amazon S3"
                    );
                    return Some(false);
                }
                None => {
                    ::tracing::warn!(
                        bucket = %bucket,
                        "nothing answered a completed run's output write: this emulator has no \
                         Amazon S3 to store it in"
                    );
                    return None;
                }
            },
        }
    }
    Some(true)
}
