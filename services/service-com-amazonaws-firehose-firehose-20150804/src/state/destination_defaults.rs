// SPDX-License-Identifier: CC0-1.0

//! The buffering a destination configuration is in force with when it named none.
//!
//! `BufferingHints` is a pair of conditions on one buffer and the member is optional, so a
//! destination that named neither is buffered by what Firehose applies for it — and that is
//! both what the delivery path acts on ([`super::delivery`]) and what
//! `DescribeDeliveryStream` reports, so the selection lives here once rather than in each.
//!
//! An extended Amazon S3 destination has TWO such sizes: the plain documented 5 MiB, and
//! the larger buffer Firehose applies where a delivered object is assembled from the whole
//! buffer rather than written through — format conversion to Parquet or ORC, and dynamic
//! partitioning.

use crate::ops::types::{BufferingHints, ExtendedS3DestinationConfiguration};

/// `BufferingHints$SizeInMBs` when the configuration names none: "The default value is 5."
pub const DEFAULT_SIZE_IN_MBS: i32 = 5;

/// `BufferingHints$IntervalInSeconds` when the configuration names none: "The default value
/// is 300."
pub const DEFAULT_INTERVAL_IN_SECONDS: i32 = 300;

/// The buffer size an extended Amazon S3 destination that named none is buffered to when
/// its objects are ASSEMBLED from the whole buffer — the largest size `SizeInMBs` admits
/// (its modelled range is 1..128).
///
/// The model documents only the plain 5 MiB default; this size is recorded behaviour, read
/// off the description AWS serves for such a destination created without `BufferingHints`.
/// A buffer that becomes one Parquet or ORC file, or one object per partition key, is
/// written whole, so Firehose holds far more of it before delivering than it does for a
/// destination whose records are written through as they arrive.
pub const ASSEMBLED_OBJECT_SIZE_IN_MBS: i32 = 128;

/// The buffer size Firehose applies to an extended Amazon S3 destination whose create named
/// no `SizeInMBs`.
///
/// [`ASSEMBLED_OBJECT_SIZE_IN_MBS`] where the destination's objects are assembled from the
/// whole buffer — a `DataFormatConversionConfiguration` in force ("convert data from the
/// JSON format to the Parquet or ORC format before writing it to Amazon S3", which
/// "Defaults to `true`" unless `Enabled` says otherwise) or an enabled
/// `DynamicPartitioningConfiguration` ("creates smaller data sets from the streaming data
/// by partitioning it based on partition keys") — and the documented
/// [`DEFAULT_SIZE_IN_MBS`] for every other such destination.
#[must_use]
pub fn extended_s3_default_size_in_mbs(config: &ExtendedS3DestinationConfiguration) -> i32 {
    let converts = config
        .data_format_conversion_configuration
        .as_ref()
        .is_some_and(|conversion| conversion.enabled != Some(false));
    let partitions = config
        .dynamic_partitioning_configuration
        .as_ref()
        .is_some_and(|partitioning| partitioning.enabled == Some(true));
    if converts || partitions {
        ASSEMBLED_OBJECT_SIZE_IN_MBS
    } else {
        DEFAULT_SIZE_IN_MBS
    }
}

/// The buffering an extended Amazon S3 destination is in force with: each hint the create
/// supplied, and the size and interval Firehose applies where it supplied none.
#[must_use]
pub fn extended_s3_buffering_hints(config: &ExtendedS3DestinationConfiguration) -> BufferingHints {
    let hints = config.buffering_hints.as_ref();
    BufferingHints {
        size_in_m_bs: hints
            .and_then(|hints| hints.size_in_m_bs)
            .or_else(|| Some(extended_s3_default_size_in_mbs(config))),
        interval_in_seconds: hints
            .and_then(|hints| hints.interval_in_seconds)
            .or(Some(DEFAULT_INTERVAL_IN_SECONDS)),
    }
}
