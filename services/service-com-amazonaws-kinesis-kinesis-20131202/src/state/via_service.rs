// SPDX-License-Identifier: CC0-1.0

//! The value of the `kms:ViaService` condition key for a use of a KMS key this service makes
//! on another principal's behalf.
//!
//! Both halves of this service that weigh a key policy need it — a data-plane call's
//! ([`super::stream_key_use`]) and a channel's service execution role
//! ([`super::channel_key_access`]) — and it is a property of the whole service's calls to KMS
//! rather than of either half, so it is stated here once: a statement scoped to one Region's
//! Kinesis use of a key is then decided the same way wherever it is read.

/// This service's own regional endpoint name, which is what a key policy statement scoped by
/// `kms:ViaService` is written against.
#[must_use]
pub fn via_service(region: &str) -> String {
    format!("{}.{region}.amazonaws.com", super::SERVICE_ARN_NAMESPACE)
}
