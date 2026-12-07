// SPDX-License-Identifier: CC0-1.0

//! AWS Storage Gateway's published default-quota catalog.

use super::*;

/// AWS Storage Gateway's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `storagegateway` service code
/// (what `aws service-quotas list-aws-default-service-quotas --service-code
/// storagegateway` reports, which is the "AWS Storage Gateway quotas" pages of its user
/// guide), and the `QuotaCode`s that catalog is keyed on.
///
/// Storage Gateway publishes its quotas PER GATEWAY TYPE — the volumes a volume gateway
/// serves, the shares a file gateway serves and the virtual tapes a tape gateway serves —
/// which is why most rows are named for the plane of one gateway rather than for the
/// account. A row that measures a capacity carries the unit AWS publishes it in rather
/// than being a bare count, except where the service names the unit IN the quota's own
/// name and publishes `Unit` `None` for it.
///
/// THE CAPACITY CLASS. The upload-buffer and cache bounds of a gateway type are published
/// as one class: the name is `<Gateway type> <Plane> <Minimum|Maximum> in <unit>`, the unit
/// is named IN that name so `Unit` is `None`, the row is NOT adjustable, and the sentence
/// is `<Minimum|Maximum> <plane> size for <Gateway Type>`. The recorded listing states
/// seven rows of the class — the cached and tape gateways' upload-buffer minimums, the tape
/// gateway's cache minimum, the file gateway's cache maximum, the tape and cached volume
/// gateways' upload-buffer MAXIMUMS (`L-2EC26EAB` and `L-FF1BE522`, both 2 TiB) and the
/// cached volume gateway's cache MINIMUM (`L-803470D8`, 150 GiB) — which is the source for
/// the further rows of it below, the stored volume gateway's upload-buffer maximum
/// (`L-99E991AF`) among them.
///
/// The recorded listing states the quota published under `L-311F8856` (the largest virtual
/// tape, 15, with the unit in the name), under `L-6D83F84B` (the cached volume gateway's
/// upload-buffer minimum, 150), under `L-87640A7E` (the tape gateway's upload-buffer
/// minimum, 150), under `L-F3EDDF8C` (the tape gateway's cache minimum, 150), under
/// `L-F5915598` (the file gateway's cache MAXIMUM, 64, with the unit in the name), under
/// `L-4951D254` (the total size of the tapes of one virtual tape library, 1, with the unit
/// in the name), under `L-C86341FE` (the longest path, 1024 Bytes), under `L-E0AEEBAC` (the
/// STORED volume gateway's upload-buffer minimum, 150), under `L-81A6E497` (the size of one
/// stored volume, 16, with the unit in the name), under `L-14F83003` (the cached volume
/// gateway's cache MAXIMUM, 64, with the unit in the name and published as NOT adjustable),
/// under `L-CEFD39A0` (the file shares of one Amazon S3 bucket, 1), under `L-59D49F15`
/// (the TAPE gateway's cache maximum), under `L-2E88EE16` (the size of one CACHED volume,
/// 32, with the unit in the name), under `L-761F1680` (the CACHED VOLUMES of one gateway,
/// 32, in `Unit` `None`), under `L-BD85E1A6` (the FILE gateway's cache MINIMUM, 150, NOT
/// adjustable), under `L-96D17DE9` (the smallest virtual tape, whose name carries the GiB
/// it is measured in), under `L-2232E8E3` (the virtual TAPES of one virtual tape library,
/// 1500), under `L-98F44425` (the size of one FILE, 5 Terabytes), under `L-5308FBCA` (the
/// total size of the stored volumes of one gateway, whose name carries the TiB it is
/// measured in so `Unit` is `None`), under `L-7B01AFFB` (the STORED VOLUMES of one gateway,
/// as a bare count) and under `L-58DCC961` (the
/// file shares of one gateway), beside the sentence the service words each of those
/// with. The virtual-tape count, the cache-disk count, the tag count, the snapshot-schedule
/// volume count, the cached volume storage of a gateway, the automatic tape creation policy
/// count, the NFS client count, the bandwidth-schedule interval count and the largest file
/// written through a share this catalog used to key on those codes are NOT published here:
/// no source available here states AWS's code for them, so they are left to the
/// default-quota-set gap rather than served under another quota's code. A row whose
/// published `Description` no source available here states carries none, rather than a
/// sentence this emulator words itself.
///
/// The recorded listing also states the quota published under `L-6F75AC83` (the total size
/// the CACHED VOLUMES of one gateway may reach, 1024, of the total-size class whose unit is
/// named in the quota's own name, worded as this service words that class for its
/// stored-volume row).
///
/// The upload-buffer disk count, the account's custom tape pools, the cache storage of one
/// gateway, the total virtual-tape storage of one gateway, the gateways of a Region, the
/// upload-buffer storage of one gateway, the virtual tapes of the tape archive and the
/// audit-log destinations of one file share are left with no code of their own and are
/// therefore published under no row: minting a code for them would assert an identity AWS
/// never assigned.
///
/// THE ADJUSTABILITY OF A CODE is reported by the recorded listing per CODE rather than per
/// plane, so every row below carries the adjustability recorded for ITS code rather than
/// one its plane would imply.
pub(in crate::state) fn storagegateway_quotas() -> Vec<QuotaRow> {
    vec![
        // The cache of ONE CACHED VOLUME gateway, whose unit the service names IN the
        // quota's own name, published as NOT adjustable.
        quota("Cached volume gateway Cache Maximum in TiB", 64.0)
            .code("L-14F83003")
            .fixed()
            .describe("Maximum cache size for Cached Volume Gateway"),
        // The virtual TAPES of one virtual tape library, which the recorded listing
        // publishes under this code with the sentence that names the library the tapes
        // belong to.
        quota("Max virtual tapes in a VTL", 1500.0)
            .code("L-2232E8E3")
            .fixed()
            .describe("Maximum number of virtual tapes for a virtual tape library (VTL)"),
        // The size of ONE CACHED volume, whose unit the service names IN the quota's own
        // name and publishes `Unit` `None` for.
        quota("Cached volume size in TiB", 32.0)
            .code("L-2E88EE16")
            .fixed()
            .describe("Maximum size of a cached volume"),
        // The upload buffer of ONE TAPE gateway at its MAXIMUM, which the recorded listing
        // publishes under this code: a row of the capacity class, so the unit is named IN
        // the quota's own name and `Unit` is `None`. The size of one cached volume this
        // code had carried is the plane this catalog publishes under `L-2E88EE16` above, so
        // it publishes no second row for it.
        quota("Tape gateway Upload Buffer Maximum in TiB", 2.0)
            .code("L-2EC26EAB")
            .fixed()
            .describe("Maximum upload buffer size for Tape Gateway"),
        quota("Max size of a virtual tape in TiB", 15.0)
            .code("L-311F8856")
            .fixed()
            .describe("Maximum size of a virtual tape"),
        // The tapes of ONE virtual tape library, whose unit the service names IN the
        // quota's own name and publishes `Unit` `None` for.
        quota("Total size of tapes in a virtual tape library in PiB", 1.0)
            .code("L-4951D254")
            .fixed()
            .describe("Total size of all tapes in a virtual tape library (VTL)"),
        // The total size of the STORED VOLUMES of one gateway, whose unit the service
        // names IN the quota's own name and publishes `Unit` `None` for.
        quota("Size of all stored volumes per gateway in TiB", 512.0)
            .code("L-5308FBCA")
            .fixed()
            .describe("Total size of all stored volumes for a gateway"),
        quota("File shares per gateway", 50.0)
            .code("L-58DCC961")
            .fixed()
            .describe("Maximum number of file shares per gateway"),
        // The cache of ONE TAPE gateway, whose unit the service names IN the quota's own
        // name, published like the file gateway's cache maximum.
        quota("Tape gateway Cache Maximum in TiB", 64.0)
            .code("L-59D49F15")
            .fixed()
            .describe("Maximum cache size for Tape Gateway"),
        quota("Cached volume gateway Upload Buffer Minimum in GiB", 150.0)
            .code("L-6D83F84B")
            .fixed()
            .describe("Minimum upload buffer size for Cached Volume Gateway"),
        // The total size of the CACHED VOLUMES of one gateway, which the recorded listing
        // publishes under this code: the total-size class of the service, whose unit is
        // named IN the quota's own name so `Unit` is `None`, worded as the stored-volume
        // row of the same class (`L-5308FBCA`) is.
        quota("Size of all cached volumes per gateway in TiB", 1024.0)
            .code("L-6F75AC83")
            .fixed()
            .describe("Total size of all cached volumes for a gateway"),
        // The CACHED VOLUMES of one gateway, which the recorded listing publishes under
        // this code as a bare count.
        quota("Cached volumes per gateway", 32.0)
            .code("L-761F1680")
            .fixed()
            .describe("Maximum number of cached volumes per gateway"),
        // The STORED VOLUMES of one gateway, which the recorded listing publishes under
        // this code as a bare count. Its published figure is the one this catalog carries
        // for that plane.
        quota("Stored volumes per gateway", 32.0)
            .code("L-7B01AFFB")
            .fixed()
            .describe("Maximum number of stored volumes per gateway"),
        // The cache of ONE CACHED VOLUME gateway at its MINIMUM, which the recorded listing
        // publishes under this code: a row of the capacity class, at the 150 GiB this
        // service publishes every cache and upload-buffer minimum at.
        quota("Cached volume gateway Cache Minimum in GiB", 150.0)
            .code("L-803470D8")
            .fixed()
            .describe("Minimum cache size for Cached Volume Gateway"),
        // The size of ONE STORED volume, whose unit the service names IN the quota's own
        // name and publishes `Unit` `None` for.
        quota("Stored volume size in TiB", 16.0)
            .code("L-81A6E497")
            .fixed()
            .describe("Maximum size of a stored volume"),
        quota("Tape gateway Upload Buffer Minimum in GiB", 150.0)
            .code("L-87640A7E")
            .fixed()
            .describe("Minimum upload buffer size for Tape Gateway"),
        // The SMALLEST virtual tape, whose unit the service names IN the quota's own name.
        // Its published figure is not among the data available here, so it carries the one
        // this code's row has carried, marked here rather than cited.
        quota("Minimum size of a virtual tape in GiB", 100.0)
            .code("L-96D17DE9")
            .fixed()
            .describe("Minimum size of a virtual tape"),
        // The size of ONE FILE a gateway writes through a share, which the recorded
        // listing publishes under this code in Terabytes with the sentence that names the
        // Amazon S3 object the file becomes.
        quota("File size", 5.0)
            .code("L-98F44425")
            .unit("Terabytes")
            .fixed()
            .describe(
                "The maximum size of an individual file, which is the maximum size of an \
                 individual object in Amazon S3",
            ),
        // The upload buffer of ONE STORED VOLUME gateway at its MAXIMUM, which the recorded
        // listing publishes under this code: a row of the capacity class, so the unit is
        // named IN the quota's own name and `Unit` is `None`.
        quota("Stored volume gateway Upload Buffer Maximum in TiB", 2.0)
            .code("L-99E991AF")
            .fixed()
            .describe("Maximum upload buffer size for Stored Volume Gateway"),
        // The cache of ONE FILE gateway, whose unit the service names IN the quota's own
        // name, published as NOT adjustable because it is a hard minimum.
        quota("File gateway Cache Minimum in GiB", 150.0)
            .code("L-BD85E1A6")
            .fixed()
            .describe("Minimum cache size for File Gateway"),
        // The longest path a gateway serves, which the service publishes in Bytes.
        quota("Path length", 1024.0)
            .code("L-C86341FE")
            .unit("Bytes")
            .fixed()
            .describe("Maximum path length"),
        quota("File shares per S3 bucket", 1.0)
            .code("L-CEFD39A0")
            .fixed()
            .describe("Maximum number of file shares per Amazon S3 bucket"),
        // The upload buffer of ONE STORED VOLUME gateway, whose unit the service names IN
        // the quota's own name.
        quota("Stored volume gateway Upload Buffer Minimum in GiB", 150.0)
            .code("L-E0AEEBAC")
            .fixed()
            .describe("Minimum upload buffer size for Stored Volume Gateway"),
        quota("Tape gateway Cache Minimum in GiB", 150.0)
            .code("L-F3EDDF8C")
            .fixed()
            .describe("Minimum cache size for Tape Gateway"),
        // The cache of ONE file gateway, whose unit the service names IN the quota's own
        // name and publishes `Unit` `None` for.
        quota("File gateway Cache Maximum in TiB", 64.0)
            .code("L-F5915598")
            .fixed()
            .describe("Maximum cache size for File Gateway"),
        // The upload buffer of ONE CACHED VOLUME gateway at its MAXIMUM, which the recorded
        // listing publishes under this code with the sentence of the capacity class, at the
        // 2 TiB that class's recorded tape-gateway row (`L-2EC26EAB`) is published at.
        quota("Cached volume gateway Upload Buffer Maximum in TiB", 2.0)
            .code("L-FF1BE522")
            .fixed()
            .describe("Maximum upload buffer size for Cached Volume Gateway"),
    ]
}
