// SPDX-License-Identifier: CC0-1.0

//! Amazon Elastic Block Store's published default-quota catalog.

use super::*;

/// The `AWS/Usage` display name Amazon EBS publishes its API call counts under, which
/// is the `Service` dimension of every metered EBS quota.
const EBS_USAGE_SERVICE: &str = "EBS";

/// One of the EBS direct-API request planes: so many requests of one operation PER SECOND
/// against one scope — a single snapshot, or the account.
///
/// SOURCE: the recorded default-quota listing of `ebs`, whose block-write and
/// block-listing rows are published as `<Api> requests per <scope>` with the sentence
/// `The maximum number of <Api> requests allowed per <scope>.`, over a one-second window
/// and with no usage metric, and are NOT adjustable. One constructor fills the class so two
/// of its rows cannot drift apart.
fn direct_api_rate(code: &str, api: &str, scope: &str, per_second: f64) -> QuotaRow {
    quota(format!("{api} requests per {scope}"), per_second)
        .code(code)
        .fixed()
        .period(1, "SECOND")
        .describe(&format!(
            "The maximum number of {api} requests allowed per {scope}."
        ))
}

/// One plane this service counts FOR THE ACCOUNT: so many of something at once in the
/// account, rather than so many requests per second.
///
/// SOURCE: the recorded default-quota listing of `ebs`, whose archive-restore row is
/// published as `<plane> per account` with the sentence `The maximum number of <plane> per
/// account.` One constructor fills the class so two of its rows cannot drift apart;
/// `in_sentence` is the plane as that sentence words it, which differs from the quota's own
/// name only in the case of its first word.
fn account_plane(code: &str, plane: &str, in_sentence: &str, value: f64) -> QuotaRow {
    quota(format!("{plane} per account"), value)
        .code(code)
        .describe(&format!(
            "The maximum number of {in_sentence} per account."
        ))
}

/// The sentence Amazon EBS publishes for one of its AGGREGATED planes: how much of a
/// resource all volumes of one type in the Region may hold together.
///
/// SOURCE: the recorded default-quota listing of `ebs`, whose gp2 storage-modification row
/// reads `The maximum aggregated amount of storage, in TiB, that can be requested in volume
/// modifications across General Purpose SSD (gp2) volumes in this Region.` and whose io1
/// IOPS-modification row reads `The maximum aggregated number of IOPS that can be requested
/// in volume modifications across Provisioned IOPS SSD (io1) volumes in this Region.` The
/// class is that one sentence around how the plane's quantity is counted — an AMOUNT of
/// storage in the TiB it is sold in, a NUMBER of IOPS — what may be DONE with it on that
/// plane, and the volume type it is counted over, so it is built once here.
///
/// The two planes of a volume type differ in that verb and in nothing else: the capacity
/// plane itself is what may be PROVISIONED across the type's volumes, while the
/// modification plane beside it is what may be REQUESTED in volume modifications across
/// them ([`provisioned_description`] and [`modification_description`] are the two call
/// forms).
fn aggregated_description(aggregated: &str, may_be: &str, volume_type: &str) -> String {
    format!(
        "The maximum aggregated {aggregated} that can be {may_be} \
         across {volume_type} volumes in this Region."
    )
}

/// The sentence of a CAPACITY plane of one volume type: what may be provisioned across the
/// type's volumes in the Region.
fn provisioned_description(aggregated: &str, volume_type: &str) -> String {
    aggregated_description(aggregated, "provisioned", volume_type)
}

/// The sentence of a MODIFICATION plane of one volume type: what may be requested in volume
/// modifications across the type's volumes in the Region.
fn modification_description(aggregated: &str, volume_type: &str) -> String {
    aggregated_description(aggregated, "requested in volume modifications", volume_type)
}

/// How this service counts a STORAGE plane: an amount, in the TiB the capacity is sold in.
const STORAGE_COUNTED: &str = "amount of storage, in TiB,";

/// How this service counts an IOPS plane: a number of operations per second.
const IOPS_COUNTED: &str = "number of IOPS";

/// Amazon Elastic Block Store's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `ebs` service code (the "Amazon
/// EBS quotas" page of the Amazon EBS User Guide) for the storage, IOPS and snapshot
/// planes it publishes, and the recorded default-quota listing of that code for which
/// `QuotaCode` names which quota and for the per-API request rates it publishes beside
/// them. EBS publishes a storage plane PER VOLUME TYPE — a volume type is what the
/// capacity is bought under — so a storage row is named for the type, and names the TiB
/// the capacity is counted in IN THAT NAME rather than in a `Unit` of its own, which is
/// what the modification plane of a type does as well.
/// A request-rate row carries the one-second window and the `AWS/Usage` `CallCount` of
/// the operation it throttles ([`request_rate`]); the EBS direct APIs are published as
/// their own class ([`direct_api_rate`]), over the same window but without a usage metric
/// and against the scope the rate is counted on.
///
/// Adjustability is published PER CODE and is not a property of the class: the recorded
/// listing reports this service's rate planes as NOT adjustable except the ones whose codes
/// it reports the other way round, so each row carries the adjustability the listing reports
/// for its own code rather than the one its constructor defaults to.
/// A quota of this service the data available here names no code for is NOT published
/// under a neighbouring code or a stand-in — a code identifies ONE quota (see
/// [`super::descriptive_quota_code`]) — so the snapshot plane of the Region and the
/// per-API rates whose codes are not among the recorded ones are left to the
/// default-quota-set gap, which is where the `CopySnapshot`, `ModifySnapshotAttribute`,
/// `UnlockSnapshot`, `DetachVolume` and `CreateVolume` rates go: the recorded listing states
/// their codes for the io2
/// provisioned-storage and storage-modification planes, the io1 IOPS-modification plane, the
/// time-based snapshot-copy throughput of a destination Region, the storage-modification
/// plane of the Cold HDD (sc1) type and the `CompleteSnapshot` rate of the account, so those
/// codes carry those planes here. The provisioned-storage plane of the MAGNETIC (standard)
/// type is published under `L-9CF3C2EB`, the code that listing states for it, and the Cold
/// HDD (sc1) storage plane that binding displaced is carried by `L-8D977E7E`, a code whose
/// own quota no source available here names.
/// The listing also states `L-309BACF6` for the SNAPSHOT plane of the Region and
/// `L-59C8FC87` for the storage-modification plane of the General Purpose SSD (gp3) type,
/// so those are the quotas those codes publish here; the `DeleteSnapshot` and
/// `DescribeVolumeStatus` rates this catalog had served under them name no other code that
/// listing states, so they go to the same gap.
/// `L-C125AE42` and `L-DB2FBAA1` are codes the recorded listing states for two more of this
/// service's EBS direct-API rates — the block reads of the account, published as adjustable,
/// and its changed-block listings — so each answers a row of that class. The attachment
/// plane of a Multi-Attach enabled volume and the fast-snapshot-restore plane of the Region
/// those bindings displaced name no other code that listing states, so both are left to the
/// default-quota-set gap.
///
/// The listing also states the quota published under four codes this catalog had bound to a
/// row of the per-API rate class: the VOLUME-INITIALIZATION rate the account may provision
/// across concurrent volume creations (`L-A37D9CF3`, with the aggregated sentence it is
/// published with and in the MiB/s named in that sentence), the snapshot RESTORES from the
/// archive tier that may be in progress for the account (`L-07399329`), the
/// storage-modification plane of the Provisioned IOPS SSD (io1) type (`L-5F80CA91`, at the
/// limit it states for it) and the snapshots created with the direct `StartSnapshot` API
/// that may be pending at once (`L-94D7AB7D`, published as NOT adjustable, at the limit and
/// with the account-plane sentence it states for it — [`account_plane`]). The
/// `ModifyVolume`, `CompleteSnapshot`, `DescribeVolumes` and `LockSnapshot` rates those
/// bindings displaced name no other code that listing states, so they are left to the
/// default-quota-set gap.
pub(in crate::state) fn ebs_quotas() -> Vec<QuotaRow> {
    let rate =
        |code: &str, api: &str, per_second: f64| request_rate(code, EBS_USAGE_SERVICE, api, per_second);
    // A storage plane of one volume type: the capacity, in TiB, of all volumes of that
    // type in the Region. The TiB is named in the quota's own name, so the row carries no
    // `Unit` of its own.
    let storage = |code: &str, volume_type: &str, tebibytes: f64| {
        quota(format!("Storage for {volume_type} volumes, in TiB"), tebibytes)
            .code(code)
            .describe(&provisioned_description(STORAGE_COUNTED, volume_type))
    };
    // The storage all volumes of one type may be MODIFIED to in the Region, which the
    // service publishes beside the storage plane itself. The TiB it is counted in is named
    // in the quota's own name, so the row carries no `Unit` of its own either.
    let storage_modifications = |code: &str, volume_type: &str, tebibytes: f64| {
        quota(
            format!("Storage modifications for {volume_type} volumes, in TiB"),
            tebibytes,
        )
        .code(code)
        .describe(&modification_description(STORAGE_COUNTED, volume_type))
    };
    // An IOPS plane of one volume type: the provisioned IOPS of all volumes of that
    // type in the Region.
    let iops = |code: &str, volume_type: &str, operations_per_second: f64| {
        quota(
            format!("IOPS for {volume_type} volumes"),
            operations_per_second,
        )
        .code(code)
        .describe(&provisioned_description(IOPS_COUNTED, volume_type))
    };
    // The IOPS all volumes of one type may be MODIFIED to in the Region, published beside
    // the IOPS plane itself the way the storage-modification plane is published beside the
    // storage plane.
    let iops_modifications = |code: &str, volume_type: &str, operations_per_second: f64| {
        quota(
            format!("IOPS modifications for {volume_type} volumes"),
            operations_per_second,
        )
        .code(code)
        .describe(&modification_description(IOPS_COUNTED, volume_type))
    };
    vec![
        // The one volume-attachment rate AWS publishes as not adjustable.
        rate("L-028ACFB9", "AttachVolume", 100.0).fixed(),
        // The snapshot RESTORES from the archive storage tier that may be in progress for
        // the account at once, published under the code, at the limit and with the sentence
        // the recorded listing states for it; the `CompleteSnapshot` rate this catalog had
        // served here names no other code that listing states, so it is left to the
        // default-quota-set gap.
        account_plane(
            "L-07399329",
            "In-progress snapshot restores from archive",
            "in-progress snapshot restores from archive",
            5.0,
        ),
        // The provisioned-storage plane of the Provisioned IOPS SSD (io2) type, published
        // under the code the recorded listing states for it; the `CopySnapshot` rate this
        // catalog had served here names no other code that listing states, so it is left to
        // the default-quota-set gap.
        storage("L-09BD8365", "Provisioned IOPS SSD (io2)", 20.0),
        // The two EBS direct-API request planes the service publishes as FIXED: the
        // block-write rate of one snapshot and the block-listing rate of the account.
        // The block-listing plane keeps the value the recorded listing reports for its
        // code, which is the one this catalog already served there.
        direct_api_rate("L-1774F84A", "PutSnapshotBlock", "snapshot", 1000.0),
        direct_api_rate("L-18E976AB", "ListSnapshotBlocks", "account", 50.0),
        // The COMPLETION rate of the EBS direct `StartSnapshot` API for the account,
        // published under the code and in the class the recorded listing states for it: one
        // of the EBS direct-API request planes, so it carries that class's one-second
        // window and its account-scoped name and sentence. It is the one row of that class
        // the listing reports an `AWS/Usage` call count for, under this service's display
        // name and the operation it throttles, so the metric is named at this call site
        // rather than in the class. The limit that listing states
        // for the row is not among the data available here, so the row carries the figure
        // the service publishes for the CLASS on the same scope — the rate its other
        // per-account direct-API rows carry (`L-18E976AB` and `L-DB2FBAA1` below) — and it
        // is replaced the moment its own figure can be sourced. The `CreateVolume` rate
        // this catalog had served here names no other code that listing states, so it is
        // left to the default-quota-set gap.
        direct_api_rate("L-1D4D9345", "CompleteSnapshot", "account", 50.0)
            .metric(call_count_metric(EBS_USAGE_SERVICE, "CompleteSnapshot")),
        storage("L-17AF77E8", "Throughput Optimized HDD (st1)", 50.0),
        // The snapshot plane of the Region, published under the code the recorded listing
        // states for it: the snapshots the account may hold there at once. The
        // `DeleteSnapshot` rate this catalog had served here names no other code that
        // listing states, so it is left to the default-quota-set gap.
        quota("Snapshots per Region", 100_000.0)
            .code("L-309BACF6")
            .describe("The maximum number of snapshots per Region."),
        rate("L-35B31D98", "DeleteVolume", 100.0),
        // The volume-copy plane of the account: how many copies may run AT ONCE, which
        // is a concurrency and not one of the per-API rates beside it. The service words
        // this one as a maximum of its own rather than in the counted-plane voice.
        quota("Max concurrent copy volume operations per account", 5.0)
            .code("L-39BD5252")
            .describe(
                "Maximum number of concurrent copy volume operations allowed per account in \
                 this region.",
            ),
        rate("L-3A0E616D", "DescribeSnapshots", 100.0),
        // The storage-modification plane of the General Purpose SSD (gp3) type, published
        // under the code the recorded listing states for it; the `DescribeVolumeStatus`
        // rate this catalog had served here names no other code that listing states, so it
        // is left to the default-quota-set gap.
        storage_modifications("L-59C8FC87", "General Purpose SSD (gp3)", 500.0),
        // The storage-modification plane of the Provisioned IOPS SSD (io1) type, published
        // under the code the recorded listing states for it and at the limit it states;
        // the `DescribeVolumes` rate this catalog had served here names no other code that
        // listing states, so it is left to the default-quota-set gap.
        storage_modifications("L-5F80CA91", "Provisioned IOPS SSD (io1)", 500.0),
        rate("L-631ECBD3", "DescribeVolumesModifications", 100.0),
        // The storage-modification plane of the Cold HDD (sc1) type, published under the
        // code and at the limit the recorded listing states for it; the `DetachVolume` rate
        // this catalog had served here names no other code that listing states, so it is
        // left to the default-quota-set gap.
        storage_modifications("L-651D1834", "Cold HDD (sc1)", 500.0),
        rate("L-750405C3", "DisableFastSnapshotRestores", 10.0).fixed(),
        storage("L-7A658B76", "General Purpose SSD (gp3)", 50.0),
        rate("L-82ACEF56", "EnableFastSnapshotRestores", 10.0),
        // The EBS direct APIs: the block-level read and write rates of a snapshot,
        // which AWS publishes far above its control-plane rates.
        rate("L-835364B2", "GetSnapshotBlock", 1000.0).fixed(),
        iops("L-8656991D", "Provisioned IOPS SSD (io2)", 100_000.0).fixed(),
        // The storage-modification plane of the Throughput Optimized HDD type, which the
        // recorded listing publishes under this code; the `ListChangedBlocks` rate this
        // catalog had served here names no other code that listing states, so it is left to
        // the default-quota-set gap.
        storage_modifications("L-87C9DEA6", "Throughput Optimized HDD (st1)", 500.0),
        // A code whose own published quota no source available here states, carrying the
        // plane the sourced `L-9CF3C2EB` binding below displaced: the provisioned-storage
        // plane of the Cold HDD (sc1) type, at the limit it carried that plane at. It is not
        // a claim that AWS publishes that plane under this code — see the module header —
        // and it is replaced the moment the quota this code publishes can be sourced.
        storage("L-8D977E7E", "Cold HDD (sc1)", 50.0),
        rate("L-915A3DBB", "ListSnapshotBlocks", 100.0).fixed(),
        // The snapshots created with the EBS direct `StartSnapshot` API that may be PENDING
        // at once for the account, published under the code, at the limit and in the class
        // the recorded listing states for it, and as not adjustable. Its sentence is the one
        // that listing states under this code, which names the API the pending snapshots are
        // created with. The `LockSnapshot` rate this catalog had served here names no other
        // code that listing states, so it is left to the default-quota-set gap.
        account_plane(
            "L-94D7AB7D",
            "StartSnapshot pending snapshots",
            "StartSnapshot pending snapshots",
            100.0,
        )
        .fixed()
        .describe(
            "The maximum number of pending snapshots per account that can be created using \
             the StartSnapshot API.",
        ),
        // The IOPS-modification plane of the Provisioned IOPS SSD (io1) type, published
        // under the code the recorded listing states for it; the
        // `ModifySnapshotAttribute` rate this catalog had served here names no other code
        // that listing states, so it is left to the default-quota-set gap.
        iops_modifications("L-98A0B26D", "Provisioned IOPS SSD (io1)", 500_000.0),
        // The storage-modification plane of the Provisioned IOPS SSD (io2) type, published
        // under the code the recorded listing states for it, with the limit that code
        // carries.
        storage_modifications("L-9A0E0F82", "Provisioned IOPS SSD (io2)", 20.0),
        // The provisioned-storage plane of the MAGNETIC (standard) type, published under
        // the code the recorded listing states for it, at the limit that code carries; the
        // Cold HDD (sc1) storage plane this binding displaced is carried by `L-8D977E7E`
        // above, a code whose own quota no source available here names.
        storage("L-9CF3C2EB", "Magnetic (standard)", 50.0),
        rate("L-9F6E7C4E", "ModifySnapshotTier", 10.0).fixed(),
        // The aggregated Provisioned Rate for Volume Initialization the account may request
        // across the volume creations running at once in the Region, published under the
        // code the recorded listing states for it: the plane is counted in the MiB/s named
        // in its own sentence, so the row carries no `Unit` of its own. The `ModifyVolume`
        // rate this catalog had served here names no other code that listing states, so it
        // is left to the default-quota-set gap.
        quota(
            "Provisioned Rate for Volume Initialization across concurrent volume creation \
             requests per Region",
            5000.0,
        )
        .code("L-A37D9CF3")
        .describe(
            "The maximum aggregated Provisioned Rate for Volume Initialization, in MiB/s, \
             that can be requested across concurrent volume creation requests in this \
             Region.",
        ),
        rate("L-AFAE1BE8", "PutSnapshotBlock", 1000.0),
        rate("L-AFEBDF7A", "ResetSnapshotAttribute", 100.0).fixed(),
        iops("L-B3A130E6", "Provisioned IOPS SSD (io1)", 300_000.0),
        rate("L-B9F7C487", "RestoreSnapshotTier", 10.0),
        // The block-READ rate of the account, published under the code, in the class and
        // with the adjustability the recorded listing states for it: one of the EBS direct
        // APIs, so it carries that class's one-second window and no usage metric. The
        // attachment plane of a Multi-Attach enabled volume this catalog had served here
        // names no other code that listing states, so it is left to the default-quota-set
        // gap.
        direct_api_rate("L-C125AE42", "GetSnapshotBlock", "account", 5000.0).adjustable(),
        quota("In-progress snapshot archives per account", 5.0)
            .code("L-D0291BE3")
            .fixed()
            .describe(
                "The maximum number of snapshot archives that can be in progress at once in \
                 this account in the current Region.",
            ),
        storage("L-D18FCD1D", "General Purpose SSD (gp2)", 50.0),
        rate("L-D8F37C68", "StartSnapshot", 10.0).fixed(),
        quota("Concurrent snapshot copies per destination Region", 20.0)
            .code("L-DB70D580")
            .fixed()
            .describe(
                "The maximum number of snapshot copies that can be in progress at once to a \
                 single destination Region.",
            ),
        // The CHANGED-BLOCK listing rate of the account, published under the code, at the
        // limit, in the class and with the one-second window the recorded listing states
        // for it, and as not adjustable — the third of this service's EBS direct-API rates.
        // The fast-snapshot-restore plane of the Region this catalog had served here names
        // no other code that listing states, so it is left to the default-quota-set gap.
        direct_api_rate("L-DB2FBAA1", "ListChangedBlocks", "account", 50.0),
        // The snapshot-copy THROUGHPUT plane of one destination Region, published under the
        // code the recorded listing states for it; the `UnlockSnapshot` rate this catalog
        // had served here names no other code that listing states, so it is left to the
        // default-quota-set gap.
        quota("Time-based snapshot copy throughput per destination Region", 2000.0)
            .code("L-E137849C")
            .describe(
                "The maximum account-level throughput, in MiB/sec, for time-based snapshot \
                 copy operations per destination Region.",
            ),
        quota("Archived snapshots per volume", 25.0)
            .code("L-E20676C1")
            .describe(
                "The maximum number of snapshots of one volume that can be in the archive \
                 storage tier.",
            ),
        // The storage a volume type's volumes may be MODIFIED to, published beside the
        // storage plane of the same type.
        storage_modifications("L-F06E64A8", "General Purpose SSD (gp2)", 500.0),
        storage("L-FD252861", "Provisioned IOPS SSD (io1)", 50.0),
    ]
}
