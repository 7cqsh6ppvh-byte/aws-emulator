Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.create-directory-bucket-in-an-unsupported-oregon-zone-rejected s3.create-directory-bucket-local-zone-type-naming-an-availability-zone-rejected s3.directory-bucket-in-an-unsupported-zone-id-rejected s3.directory-bucket-name-naming-another-zone-rejected s3.directory-bucket-name-naming-another-zone-than-its-location-rejected s3.directory-bucket-name-zone-mismatch-rejected s3.create-directory-bucket-with-a-zone-id-unlike-its-location-rejected s3.directory-bucket-config-on-name-without-x-s3-suffix-rejected s3.directory-bucket-base-name-hyphen-at-either-end-rejected s3.directory-bucket-name-outside-lowercase-digits-hyphens-rejected s3.directory-bucket-name-over-sixty-three-characters-rejected s3.directory-bucket-head-bucket-reports-the-zone-and-region-its-name-encodes s3.directory-bucket-reports-and-serves-from-the-zone-chosen-at-create s3.directory-bucket-delete-is-final-and-a-recreated-name-starts-empty s3.directory-bucket-delete-with-a-stored-object-rejected s3.directory-bucket-complete-multipart-under-another-zone-id-name-rejected
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.create-directory-bucket-in-an-unsupported-oregon-zone-rejected|run#9|AssertionError|raise AssertionError(f"a directory bucket was created in {excluded}: {result!r}")
Issue-Key: s3.create-directory-bucket-local-zone-type-naming-an-availability-zone-rejected|_refusal#7|AssertionError|raise AssertionError(f"expected CreateBucket to be refused, it succeeded: {result!r}")
Issue-Key: s3.directory-bucket-in-an-unsupported-zone-id-rejected|run#11|AssertionError|raise AssertionError(f"a directory bucket in {unsupported!r} was created: {created!r}")
Issue-Key: s3.directory-bucket-name-naming-another-zone-rejected|run#12|AssertionError|assert got == (
Issue-Key: s3.directory-bucket-name-naming-another-zone-than-its-location-rejected|run#9|AssertionError|assert got == (
Issue-Key: s3.directory-bucket-name-zone-mismatch-rejected|run#12|AssertionError|assert got == ("InvalidRequest", "Invalid Name value for Location configuration."), (
Issue-Key: s3.create-directory-bucket-with-a-zone-id-unlike-its-location-rejected|run#15|AssertionError|assert got == expected, (
Issue-Key: s3.directory-bucket-config-on-name-without-x-s3-suffix-rejected|run#12|AssertionError|assert got == ("MalformedXML", "The XML you provided was not well-formed or did not validate "
Issue-Key: s3.directory-bucket-base-name-hyphen-at-either-end-rejected|_refusal#13|AssertionError|raise AssertionError(f"the call was expected to be refused but succeeded: {result!r}")
Issue-Key: s3.directory-bucket-name-outside-lowercase-digits-hyphens-rejected|_refused#8|AssertionError|raise AssertionError(f"CreateBucket accepted the directory bucket name {name!r}")
Issue-Key: s3.directory-bucket-name-over-sixty-three-characters-rejected|_refusal#14|AssertionError|raise AssertionError(f"the create was expected to be refused but succeeded: {answer!r}")
Issue-Key: s3.directory-bucket-head-bucket-reports-the-zone-and-region-its-name-encodes|run#9|AssertionError|assert seen == want, f"HeadBucket reported {seen!r}; expected {want!r}"
Issue-Key: s3.directory-bucket-reports-and-serves-from-the-zone-chosen-at-create|run#12|AssertionError|assert located == {
Issue-Key: s3.directory-bucket-delete-is-final-and-a-recreated-name-starts-empty|run#18|AssertionError|assert write_message == "The specified bucket does not exist.", (
Issue-Key: s3.directory-bucket-delete-with-a-stored-object-rejected|run#26|AssertionError|assert gone_message == "The specified bucket does not exist.", (
Issue-Key: s3.directory-bucket-complete-multipart-under-another-zone-id-name-rejected|run#15|AssertionError|assert got == ("NoSuchBucket", "The specified bucket does not exist."), (
Issue-Commit: 5fadb113d3382ef5635d224aef655ee04999ac19

# s3: directory-bucket (S3 Express One Zone) naming and zone validation is not enforced, and its NoSuchBucket/zone answers diverge

> _Note: this issue was identified against the code base at commit `5fadb113d3382ef5635d224aef655ee04999ac19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateBucket

## Description
Five net-new root causes in S3 Express One Zone bucket naming and zone handling.

Cause 1 of 5: a name whose zone does not exist, is unsupported, or disagrees with the request's Location is accepted.
AWS: CreateBucket for a <base>--<zone-id>--x-s3 name is refused 400 when the zone id is not an S3 Express zone in the endpoint's Region, when the name's zone disagrees with CreateBucketConfiguration/Location, or when a LocalZone location type names an Availability Zone; no bucket is created.
Emulator: every one of these creates the bucket, answering HTTP 200 with a Location and an arn:aws:s3express:<region>:<account>:bucket/<name> BucketArn.
Why: callers can create buckets in zones AWS has no capacity in, and the name's zone stops meaning anything.
Fix: the directory-bucket branch of the CreateBucket handler's name/location validation.
Traces: s3.create-directory-bucket-in-an-unsupported-oregon-zone-rejected, s3.create-directory-bucket-local-zone-type-naming-an-availability-zone-rejected, s3.directory-bucket-in-an-unsupported-zone-id-rejected, s3.directory-bucket-name-naming-another-zone-rejected, s3.directory-bucket-name-naming-another-zone-than-its-location-rejected, s3.directory-bucket-name-zone-mismatch-rejected.

Cause 2 of 5: when a name/zone mismatch IS refused, the code and message are wrong.
AWS: a name ending in another zone's id while Location names a different zone is refused 400 InvalidRequest 'Invalid Name value for Location configuration.'; a Directory CreateBucketConfiguration for a name without the --x-s3 suffix is refused with S3's own InvalidRequest message.
Emulator: answers ('InvalidBucketName', 'The specified bucket is not valid.') for both.
Fix: the same validation's error selection.
Traces: s3.create-directory-bucket-with-a-zone-id-unlike-its-location-rejected, s3.directory-bucket-config-on-name-without-x-s3-suffix-rejected.

Cause 3 of 5: base-name character and length rules are not applied.
AWS: a directory-bucket base name with a leading/trailing hyphen, characters outside [a-z0-9-], or a total name over 63 characters is refused 400 InvalidBucketName and the bucket is not created.
Emulator: the bucket is created (e.g. '-sim2real-...--usw2-az1--x-s3' succeeds HTTP 200).
Fix: the directory-bucket name grammar check in CreateBucket.
Traces: s3.directory-bucket-base-name-hyphen-at-either-end-rejected, s3.directory-bucket-name-outside-lowercase-digits-hyphens-rejected, s3.directory-bucket-name-over-sixty-three-characters-rejected.

Cause 4 of 5: HeadBucket/ListDirectoryBuckets do not report the zone the name encodes.
AWS: HeadBucket on a directory bucket answers x-amz-bucket-location-name (the zone id), x-amz-bucket-location-type and x-amz-bucket-region taken from the name/creation, and reads are served from that zone.
Emulator: the zone reported does not match the name's zone / the one chosen at create.
Fix: the HeadBucket (and bucket-metadata) directory-bucket response fields.
Traces: s3.directory-bucket-head-bucket-reports-the-zone-and-region-its-name-encodes, s3.directory-bucket-reports-and-serves-from-the-zone-chosen-at-create.

Cause 5 of 5: a write to a deleted (or wrongly-zoned) directory bucket answers the general-purpose NoSuchBucket message.
AWS: for a directory bucket the refusal is NoSuchBucket with S3 Express's own message naming the bucket; the recorded expectation is the directory-bucket wording, not 'The specified bucket does not exist'.
Emulator: answers NoSuchBucket 'The specified bucket does not exist' for a deleted directory bucket, for a bucket deleted while holding an object, and for a completion addressed to another zone's name.
Fix: the directory-bucket NoSuchBucket message in the bucket-resolution layer.
Traces: s3.directory-bucket-delete-is-final-and-a-recreated-name-starts-empty, s3.directory-bucket-delete-with-a-stored-object-rejected, s3.directory-bucket-complete-multipart-under-another-zone-id-name-rejected.

## Evidence
CreateBucket 'sim2real-dbz-<id>--usw2-az2--x-s3' in an unsupported zone: created, HTTP 200 with BucketArn 'arn:aws:s3express:us-west-2:<account>:bucket/sim2real-dbz-<id>--usw2-az2--x-s3'.
LocalZone location type naming an AZ: created, HTTP 200.
Name ending in another zone's id with Location 'usw2-az1': got ('InvalidBucketName', 'The specified bucket is not valid.'), expected ('InvalidRequest', 'Invalid Name value for Location configuration.').
Base name with a leading hyphen: created, HTTP 200, Location '.../-sim2real-...--usw2-az1--x-s3/'.
Write to a deleted directory bucket: message 'The specified bucket does not exist'.

## Steps to Reproduce
1. CreateBucket with a --x-s3 name whose zone id is not an S3 Express zone in the Region; with a LocationType LocalZone naming an AZ; with a name whose zone disagrees with CreateBucketConfiguration/Location.
2. CreateBucket with a base name starting with '-', with an uppercase letter, and with a total length over 63.
3. CreateBucket a directory bucket, then HeadBucket it and compare the location/zone headers with the name.
4. Delete a directory bucket and PutObject into it; read the NoSuchBucket message.
