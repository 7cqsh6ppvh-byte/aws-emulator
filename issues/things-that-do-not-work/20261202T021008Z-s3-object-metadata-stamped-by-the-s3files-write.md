Issue-Source: trace-sweep-divergence
Issue-Trace: s3files-nfs-mount-write-lands-in-bucket
Issue-Step: task#30
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: s3files-nfs-mount-write-lands-in-bucket
Issue-Shape-Id: com.amazonaws.s3files#S3Files
Issue-Key: s3|GetObject|2xx->2xx|$headers.x-amz-meta-file-atime
Issue-Key: s3|GetObject|2xx->2xx|$headers.x-amz-meta-file-btime
Issue-Key: s3|GetObject|2xx->2xx|$headers.x-amz-meta-file-mtime
Issue-Commit: 814223794590206ce66cb4d1a202b821479f5785

# s3 object metadata stamped by the s3files write-through reports x-amz-meta-file-btime/-atime/-mtime in the wrong shape, from one response-time clock read

> _Note: this issue was identified against the code base at commit `814223794590206ce66cb4d1a202b821479f5785`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetObject

## Description
One net-new wire divergence cluster, from fixture s3files-nfs-mount-write-lands-in-bucket step task#30 (service 's3', operation GetObject). The emulator is serving (emulator_up=true, bootstrap_signal=false, emulator_detail '/__admin/health answered 200 and the :37515 data listener accepts', 77/79 steps passed), so this is a fidelity divergence and not a bootstrap gap. The cluster carries NO stub_path and an EMPTY owned_by, so no open issue carries this replay key; it is filed here.

Cause 1 of 1: the object that an s3files mount write materialises in the backing bucket now exists and is served 200 with the correct body, but three of the POSIX time attributes stamped as user metadata — x-amz-meta-file-btime, x-amz-meta-file-atime and x-amz-meta-file-mtime — are reported in a form that does not match the shape the recording carries, and all three carry one and the same value, i.e. a single clock read rather than the file's own creation/access/modification times.

AWS: Smithy com.amazonaws.s3#GetObject (services/service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json) -> GET /{Bucket}/{Key+}, success HTTP 200; GetObjectOutput$Metadata is a string-to-string map bound with @httpPrefixHeaders 'x-amz-meta-' ('A map of metadata to store with the object in S3'), so the model constrains only that each attribute is projected as an x-amz-meta-<name> header and says nothing about its value format. The content of the file-* attributes is therefore recorded behavior only: a file written through an s3files file system lands as an object whose user metadata carries the file's POSIX attributes — x-amz-meta-file-owner, -file-group, -file-permissions, -file-btime, -file-atime, -file-mtime, -fs-id and x-amz-meta-user-agent 'aws-s3-files'. The three time attributes are the stat times of the written file, each stamped in the one fixed textual form the recording uses, and they are independent values (birth, last-access and last-modify time of that file), not copies of one another. The fixture asserts them by SHAPE precisely because the instants themselves are per-run: the requirement is the FORM of the value plus the fact that each is derived from the file's own metadata. Status 200, body, accept-ranges, content-type, etag, last-modified, x-amz-version-id, x-amz-server-side-encryption, the CRC64NVME checksum, x-amz-checksum-type, x-amz-meta-file-owner/-file-group/-file-permissions, x-amz-meta-fs-id and x-amz-meta-user-agent all matched on this step.

Emulator: the same GET answers HTTP 200, but replay reports shape_mismatch on all three headers — '$headers.x-amz-meta-file-btime: shape_mismatch (expected <shaped-not-asserted>, got 1796177223.701923405)', and identically for -file-atime and -file-mtime. This is NOT a clock-value difference (a shaped assertion tolerates a differing instant by construction); the emitted value fails the recorded shape class, i.e. the emulator renders the attribute in a different textual form — a decimal seconds-with-nanoseconds string. In addition the three headers are byte-identical to one another, so btime, atime and mtime are all filled from one clock read taken when the object was stamped rather than from the file's three distinct stat times.

Why: these attributes are the whole point of writing through a file-system front end: a client that moves data in over NFS and then reads it back through S3 — a permission-preserving restore, a backup/archive tool, a lifecycle rule or an ETL step that keys on modification time — reads the POSIX metadata off the x-amz-meta-file-* headers. A value in an unexpected form fails to parse (or parses to a wildly wrong instant) in exactly those tools, and because btime == atime == mtime the emulator can never express 'this file was modified after it was created' or 'this file has not been read since', so any incremental-copy or staleness decision taken from the metadata is wrong.

Fix: the s3files write-through metadata stamping that composes the object's user-metadata map — it must format the file-btime/-atime/-mtime attributes in the single form AWS uses and take each from the corresponding stat time of the file being materialised, rather than stamping all three from one clock read; if the stored values are correct and the rendering is not, the defect is in the GetObject response-header serializer that projects Metadata onto x-amz-meta-*.

Related open issues that do NOT carry this cluster's replay key (replay reports owned_by EMPTY for this step): 20261121T075817Z-s3-the-s3files-mount-write-through-never-materialises.md is filed on this same fixture/step for the earlier symptom (404 NoSuchKey because the write-through never materialised the object); the object now exists and is served 200, and the residual divergence is confined to these three metadata headers, which that issue's key (status 200->404 across the whole header set) does not bind. 20261117T130252Z-s3files-a-mount-target-reported-available-serves-no.md covers the earlier mount/NFS leg under service 's3files'.

Traces: s3files-nfs-mount-write-lands-in-bucket#task#30.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: 3 fixtures replayed, 79 steps total, 77 passed, 2 mismatched, 0 blocked, 0 errored, 2 divergence clusters, score 97.5%. emulator_up=true, bootstrap_signal=false, emulator_detail '/__admin/health answered 200 and the :37515 data listener accepts'. Service token 's3' is bootstrapped (get_bootstrap_status lists service-com-amazonaws-s3-amazons3; 'pending' holds only assurance and context).

[mismatch] s3files-nfs-mount-write-lands-in-bucket#task#30 GetObject — expected HTTP 200, got HTTP 200.
  divergence_key: service=s3|GetObject|status=200->200|keys=$headers.x-amz-meta-file-atime,$headers.x-amz-meta-file-btime,$headers.x-amz-meta-file-mtime
  stub_path: (empty)   owned_by: (empty)   affected_count: 1   affected: s3files-nfs-mount-write-lands-in-bucket#task#30
  detail:
    $headers.x-amz-meta-file-btime: shape_mismatch (expected '<shaped-not-asserted>', got '1796177223.701923405')
    $headers.x-amz-meta-file-atime: shape_mismatch (expected '<shaped-not-asserted>', got '1796177223.701923405')
    $headers.x-amz-meta-file-mtime: shape_mismatch (expected '<shaped-not-asserted>', got '1796177223.701923405')

  Expected (recorded AWS): each of the three headers present, in the textual form the recording carries, each derived from the corresponding stat time of the file written through the mount. The assertion is by shape, so the instant is a per-run value and is explicitly NOT the requirement — the form is.
  Actual (emulator): all three headers carry the identical string '1796177223.701923405' (decimal seconds with nanoseconds), and all three fail the recorded shape class.
  Everything else on this step matches: HTTP 200, the body (key '$' is absent from the diverging keys, so the object bytes equal the recorded payload), accept-ranges, content-type, etag, last-modified, x-amz-version-id, x-amz-server-side-encryption, x-amz-checksum-crc64nvme, x-amz-checksum-type, x-amz-meta-file-owner, x-amz-meta-file-group, x-amz-meta-file-permissions, x-amz-meta-fs-id and x-amz-meta-user-agent.

Model consulted: smithy_query query=doc shape=com.amazonaws.s3#GetObjectOutput member=Metadata on services/service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json — 'A map of metadata to store with the object in S3', projected with @httpPrefixHeaders 'x-amz-meta-'; the model places no constraint on the attribute values, so the file-* attribute forms are recorded behavior only.

## Steps to Reproduce
1. git_clone the repo and boot the emulator built from that checkout.
2. Replay wire trace set simparity-wire-aws-v1, fixture s3files-nfs-mount-write-lands-in-bucket; step task#30 (GetObject) now answers 200 and diverges only on $headers.x-amz-meta-file-btime/-atime/-mtime (shape_mismatch).
3. Shorter repro:
   a. CreateBucket, PutBucketVersioning Status=Enabled, create an s3files file system over that bucket plus a mount target, and bring up a managed node that can mount it.
   b. Mount the file system and write a small text file into it; let a moment pass between the write and the read so creation, access and modification times would genuinely differ.
   c. GET /<bucket>/<key under the file system prefix> and inspect the response headers: x-amz-meta-file-btime, x-amz-meta-file-atime and x-amz-meta-file-mtime all carry one identical decimal seconds.nanoseconds string (e.g. '1796177223.701923405') instead of three independently derived stat times rendered in AWS's form.
   d. HeadObject on the same key shows the same three values, confirming they are stored that way rather than re-derived per read.
4. Re-replay s3files-nfs-mount-write-lands-in-bucket#task#30 after the stamping path formats the three time attributes in AWS's form and sources each from the file's own stat time.
