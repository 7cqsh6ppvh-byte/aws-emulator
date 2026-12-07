// SPDX-License-Identifier: CC0-1.0

//! The CROSS-MEMBER rules a destination configuration has to satisfy to be written onto a
//! stream — the ones no single member's constraint can state, because each is about two
//! members at once.
//!
//! The model constrains every member on its own (`BufferingHints$SizeInMBs` 1..128,
//! `BufferingHints$IntervalInSeconds` 0..900, `CompressionFormat` as an enumerated type), so
//! each of these combinations passes the request boundary: it is the DESTINATION that cannot
//! be built from them. Firehose decides that while the configuration is being submitted —
//! the delivery an unbuildable destination would make could never be performed — so the
//! create that carries one registers no stream and the update that carries one leaves the
//! destination it had.
//!
//! The rules, each over the configuration that ends up IN FORCE (every hint the request
//! supplied, and the one Firehose applies where it supplied none —
//! [`super::destination_defaults`]):
//!
//! * dynamic partitioning writes ONE object per partition key out of the buffer it assembles,
//!   so the buffer it assembles cannot be a small one: its size has a floor of its own
//!   ([`DYNAMIC_PARTITIONING_SIZE_FLOOR`]) above the one the member's own range states, and
//!   the interval it is held for cannot be the zero that means "write it through"
//!   ([`DYNAMIC_PARTITIONING_INTERVAL_FLOOR`]);
//! * converting the records to Parquet or ORC assembles the delivered object out of the whole
//!   buffer as well, and that object's own encoding is the serializer's — so Firehose does not
//!   also compress it, and a destination that asks for both names an object Firehose has no
//!   single way to write.
//!
//! Asked as ONE question ([`unbuildable_destination`]) by both paths that write a destination
//! configuration (`CreateDeliveryStream`, `UpdateDestination`), exactly as the prefix grammar
//! beside it is ([`super::prefix_expression`]), and reported as the modelled
//! `InvalidArgumentException` both paths answer an argument fault with.

use crate::ops::types::ExtendedS3DestinationConfiguration;
use crate::state::destination_defaults::extended_s3_buffering_hints;
use crate::state::DestinationConfigKind;

/// The smallest `BufferingHints$SizeInMBs` a destination that partitions its objects
/// dynamically is buffered to, above the 1 MiB the member's own range admits.
///
/// A floor of the SERVICE and not of the model — no trait states it, and the refusal that
/// does is what this value comes from — so it is recorded behaviour, stated in the sentence
/// `crate::service::dynamic_partitioning_floor_message` words.
pub const DYNAMIC_PARTITIONING_SIZE_FLOOR: i32 = 64;

/// The smallest `BufferingHints$IntervalInSeconds` such a destination is buffered for: the
/// member's range admits a zero interval — a record written through as it arrives — and an
/// object assembled per partition key is never written through.
///
/// Recorded behaviour for the same reason as the size floor above, and stated in the same
/// sentence.
pub const DYNAMIC_PARTITIONING_INTERVAL_FLOOR: i32 = 60;

/// The compression format a destination whose records Firehose converts to Parquet or ORC
/// delivers its objects in: the serializer writes the object, so Firehose compresses nothing
/// on top of it. The one format the refusal for that pair names
/// (`crate::service::CONVERSION_COMPRESSION_MESSAGE`), and a value of the modelled
/// `CompressionFormat` type.
pub const CONVERTED_OBJECT_COMPRESSION_FORMAT: &str = "UNCOMPRESSED";

/// Why Firehose could not build the destination `config` describes, worded as the refusal
/// states it; `None` for a configuration it builds.
///
/// The question is about the configuration as it is IN FORCE, which is what the delivery path
/// would act on: a hint the request left out is the one Firehose applies for this destination,
/// so a create that names no buffering is judged by the buffer it really gets.
#[must_use]
pub fn unbuildable_destination(config: &DestinationConfigKind) -> Option<String> {
    // Dynamic partitioning and format conversion are members of the EXTENDED Amazon S3
    // destination alone — no other destination shape of the model declares either — so no
    // other destination can break one of these rules.
    let DestinationConfigKind::ExtendedS3(config) = config else {
        return None;
    };
    unbuffered_dynamic_partitioning(config).or_else(|| compressed_conversion(config))
}

/// The refusal a destination that partitions dynamically out of a buffer too small, or held
/// for no time at all, earns; `None` when it does not partition dynamically, or when the
/// buffer it assembles is one it can write a partition's object out of.
fn unbuffered_dynamic_partitioning(
    config: &ExtendedS3DestinationConfiguration,
) -> Option<String> {
    if !partitions_dynamically(config) {
        return None;
    }
    let hints = extended_s3_buffering_hints(config);
    if hints
        .size_in_m_bs
        .is_some_and(|size| size < DYNAMIC_PARTITIONING_SIZE_FLOOR)
    {
        return Some(crate::service::dynamic_partitioning_floor_message(
            SIZE_IN_MBS_MEMBER,
            &DYNAMIC_PARTITIONING_SIZE_FLOOR.to_string(),
        ));
    }
    if hints
        .interval_in_seconds
        .is_some_and(|interval| interval < DYNAMIC_PARTITIONING_INTERVAL_FLOOR)
    {
        return Some(crate::service::dynamic_partitioning_floor_message(
            INTERVAL_IN_SECONDS_MEMBER,
            &format!("{DYNAMIC_PARTITIONING_INTERVAL_FLOOR} {INTERVAL_UNIT}"),
        ));
    }
    None
}

/// The refusal a destination that converts its records AND compresses the object earns;
/// `None` when it converts nothing, or leaves the object uncompressed.
fn compressed_conversion(config: &ExtendedS3DestinationConfiguration) -> Option<String> {
    if !converts_records(config) {
        return None;
    }
    let compression = config.compression_format.as_deref()?;
    (compression != CONVERTED_OBJECT_COMPRESSION_FORMAT)
        .then(|| crate::service::CONVERSION_COMPRESSION_MESSAGE.to_string())
}

/// Whether `config` partitions its objects dynamically: the member says so only when it is
/// carried AND enabled ("Specifies that the dynamic partitioning is enabled for this Firehose
/// stream").
fn partitions_dynamically(config: &ExtendedS3DestinationConfiguration) -> bool {
    config
        .dynamic_partitioning_configuration
        .as_ref()
        .is_some_and(|partitioning| partitioning.enabled == Some(true))
}

/// Whether `config` converts its records to Parquet or ORC: the configuration "Defaults to
/// `true`", so carrying it is enough unless `Enabled` says otherwise — read the same way the
/// buffer Firehose applies for such a destination reads it
/// ([`super::destination_defaults::extended_s3_default_size_in_mbs`]).
fn converts_records(config: &ExtendedS3DestinationConfiguration) -> bool {
    config
        .data_format_conversion_configuration
        .as_ref()
        .is_some_and(|conversion| conversion.enabled != Some(false))
}

/// The `BufferingHints` members the dynamic-partitioning floors are stated over, spelled as
/// the model declares them: a refusal names the member the way a request writes it.
const SIZE_IN_MBS_MEMBER: &str = "BufferingHints.SizeInMBs";
/// See [`SIZE_IN_MBS_MEMBER`].
const INTERVAL_IN_SECONDS_MEMBER: &str = "BufferingHints.IntervalInSeconds";

/// The unit an interval's floor is stated in. A size's is not stated: the member's own name
/// (`SizeInMBs`) carries it, where the interval's floor is a quantity of time the sentence
/// names.
const INTERVAL_UNIT: &str = "seconds";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::{BufferingHints, DataFormatConversionConfiguration, DynamicPartitioningConfiguration};

    /// One row of the buffering table: the case, the hints the request supplied, whether
    /// dynamic partitioning is enabled, and the refusal the configuration earns.
    type BufferingRow = (
        &'static str,
        Option<BufferingHints>,
        Option<bool>,
        Option<String>,
    );

    /// One row of the compression table: the case, the conversion the request carries,
    /// the compression format it names, and whether the pair is refused.
    type CompressionRow = (
        &'static str,
        Option<Option<bool>>,
        Option<&'static str>,
        bool,
    );

    /// One extended Amazon S3 destination, with the two members these rules read.
    fn extended_s3(
        hints: Option<BufferingHints>,
        partitioning: Option<bool>,
        conversion: Option<Option<bool>>,
        compression: Option<&str>,
    ) -> DestinationConfigKind {
        DestinationConfigKind::ExtendedS3(Box::new(ExtendedS3DestinationConfiguration {
            role_arn: "arn:aws:iam::000000000000:role/r".to_string(),
            bucket_arn: "arn:aws:s3:::b".to_string(),
            buffering_hints: hints,
            compression_format: compression.map(str::to_string),
            data_format_conversion_configuration: conversion.map(|enabled| {
                DataFormatConversionConfiguration {
                    enabled,
                    ..DataFormatConversionConfiguration::default()
                }
            }),
            dynamic_partitioning_configuration: partitioning.map(|enabled| {
                DynamicPartitioningConfiguration {
                    enabled: Some(enabled),
                    ..DynamicPartitioningConfiguration::default()
                }
            }),
            ..ExtendedS3DestinationConfiguration::default()
        }))
    }

    /// The hints a case supplies.
    fn hints(size: Option<i32>, interval: Option<i32>) -> Option<BufferingHints> {
        Some(BufferingHints {
            size_in_m_bs: size,
            interval_in_seconds: interval,
        })
    }

    /// RULE: a destination that partitions dynamically is buffered to at least the floor
    /// dynamic partitioning raises each hint to, and the buffer Firehose applies where the
    /// request named none already is.
    #[test]
    fn dynamic_partitioning_raises_both_buffering_floors() {
        // (case, the supplied hints, whether partitioning is enabled, the refusal)
        let rows: &[BufferingRow] = &[
            (
                "the smallest size the member admits, with no partitioning",
                hints(Some(1), Some(60)),
                None,
                None,
            ),
            (
                "that size with partitioning carried but disabled",
                hints(Some(1), Some(60)),
                Some(false),
                None,
            ),
            (
                "one below the floor",
                hints(Some(63), Some(60)),
                Some(true),
                Some(
                    "BufferingHints.SizeInMBs must be at least 64 when Dynamic Partitioning is \
                     enabled."
                        .to_string(),
                ),
            ),
            (
                "the floor itself",
                hints(Some(64), Some(60)),
                Some(true),
                None,
            ),
            (
                "the largest size the member admits",
                hints(Some(128), Some(900)),
                Some(true),
                None,
            ),
            (
                "no hints at all, so the buffer Firehose applies",
                None,
                Some(true),
                None,
            ),
            (
                "a zero interval, which is a record written through",
                hints(Some(64), Some(0)),
                Some(true),
                Some(
                    "BufferingHints.IntervalInSeconds must be at least 60 seconds when Dynamic \
                     Partitioning is enabled."
                        .to_string(),
                ),
            ),
            (
                "an interval below the floor",
                hints(Some(64), Some(59)),
                Some(true),
                Some(
                    "BufferingHints.IntervalInSeconds must be at least 60 seconds when Dynamic \
                     Partitioning is enabled."
                        .to_string(),
                ),
            ),
            (
                "a zero interval with no partitioning, which is admitted",
                hints(Some(5), Some(0)),
                None,
                None,
            ),
        ];
        for (case, supplied, partitioning, expected) in rows {
            let config = extended_s3(supplied.clone(), *partitioning, None, None);
            let actual = unbuildable_destination(&config);
            assert_eq!(
                actual.as_deref(),
                expected.as_deref(),
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a destination whose records Firehose converts delivers the object the serializer
    /// wrote, so it is delivered uncompressed — whichever compression format the request
    /// names instead.
    #[test]
    fn a_converting_destination_compresses_nothing_on_top() {
        // (case, the conversion the request carries, the compression format, the refusal)
        let rows: &[CompressionRow] = &[
            ("no conversion and no compression", None, None, false),
            ("compression with no conversion", None, Some("GZIP"), false),
            ("conversion with no compression named", Some(None), None, false),
            (
                "conversion and the format a converted object is delivered in",
                Some(None),
                Some("UNCOMPRESSED"),
                false,
            ),
            ("conversion and GZIP", Some(None), Some("GZIP"), true),
            ("conversion and ZIP", Some(None), Some("ZIP"), true),
            ("conversion and Snappy", Some(None), Some("Snappy"), true),
            (
                "conversion and Hadoop's Snappy",
                Some(None),
                Some("HADOOP_SNAPPY"),
                true,
            ),
            // `ZSTD` is admitted by this service beyond the model's snapshot
            // (`smithy-model/local-additions.json`), and is a compression like any other.
            ("conversion and ZSTD", Some(None), Some("ZSTD"), true),
            (
                "conversion carried but disabled, beside GZIP",
                Some(Some(false)),
                Some("GZIP"),
                false,
            ),
            (
                "conversion stated as enabled, beside GZIP",
                Some(Some(true)),
                Some("GZIP"),
                true,
            ),
        ];
        for (case, conversion, compression, refused) in rows {
            let config = extended_s3(
                hints(Some(64), Some(60)),
                None,
                *conversion,
                *compression,
            );
            let actual = unbuildable_destination(&config);
            assert_eq!(
                actual.is_some(),
                *refused,
                "case {case:?}: expected refused={refused:?}, got {actual:?}"
            );
            if *refused {
                let stated = actual.unwrap_or_default();
                assert_eq!(
                    stated,
                    crate::service::CONVERSION_COMPRESSION_MESSAGE,
                    "case {case:?}: expected the sentence this rule states, got {stated:?}"
                );
            }
        }
    }

    /// RULE: these rules are about members only the extended Amazon S3 destination declares,
    /// so no destination of another type is refused by them.
    #[test]
    fn no_other_destination_type_is_judged_by_these_rules() {
        let plain = DestinationConfigKind::S3(Box::new(crate::ops::types::S3DestinationConfiguration {
            role_arn: "arn:aws:iam::000000000000:role/r".to_string(),
            bucket_arn: "arn:aws:s3:::b".to_string(),
            buffering_hints: hints(Some(1), Some(0)),
            compression_format: Some("GZIP".to_string()),
            ..crate::ops::types::S3DestinationConfiguration::default()
        }));
        let actual = unbuildable_destination(&plain);
        assert!(
            actual.is_none(),
            "case \"a plain Amazon S3 destination\": expected no refusal, got {actual:?}"
        );
    }
}
