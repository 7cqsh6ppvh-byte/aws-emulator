Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.annotation-table-disable-with-encryption-rejected s3.directory-bucket-object-annotations-rejected
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.annotation-table-disable-with-encryption-rejected|run#17|AssertionError|assert got == (
Issue-Key: s3.directory-bucket-object-annotations-rejected|run#22|AssertionError|assert put == (*_NOT_SUPPORTED, 501), f"PutObjectAnnotation on a directory bucket gave {put!r}"
Issue-Commit: 3f5451af72022c7939b1fceee3fb1e6bc7518e97

# s3: 2 net-new annotation refusal-wording causes — the disable-with-encryption refusal of UpdateBucketMetadataAnnotationTableConfiguration and the directory-bucket refusal of the four object-annotation operations both carry non-AWS messages

> _Note: this issue was identified against the code base at commit `3f5451af72022c7939b1fceee3fb1e6bc7518e97`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateBucketMetadataAnnotationTableConfiguration

## Description
Two net-new root causes in the s3 emulator's annotation surface. Both are refusal-MESSAGE divergences: the HTTP status and the error code the emulator returns are already right, but the message it serves is not the sentence AWS words for that error class, so any client (or operator) that reads the message gets a different, less specific, and in one case factually different explanation than AWS gives.

No open issue covers either cause. The nearest already-filed work is all resolved and covers different rules: 20261101T083044Z-s3-updatebucketmetadataannotationtableconfiguration-refusals-diverge-journal-table-state-check.md (the journal-table-state precondition and a dropped BucketName), 20261129T083755Z-s3-object-annotation-surface-diverges-name-payload-validation.md (annotation name/payload validation, SSE-C, delete markers, If-Match), and 20261113T030715Z-s3-putobjectannotation-the-annotationlimitexceeded-message-is-the-model.md (the AnnotationLimitExceeded sentence). Neither cause below is a REOPEN: in both cases the refusal itself is the correct behaviour — AWS refuses these requests too — only the sentence diverges.

=== Cause 1 of 2: UpdateBucketMetadataAnnotationTableConfiguration refuses a DISABLED update that also carries an EncryptionConfiguration with the generic sentence "Request invalid" instead of AWS's specific disable-with-encryption sentence ===
Failing check id: s3.annotation-table-disable-with-encryption-rejected

AWS: Smithy (services/service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json) models UpdateBucketMetadataAnnotationTableConfiguration as PUT /{Bucket}?metadataAnnotationTable with required httpPayload member AnnotationTableConfiguration -> AnnotationTableConfigurationUpdates, whose members are ConfigurationState (required, enum AnnotationConfigurationState), EncryptionConfiguration (MetadataTableEncryptionConfiguration) and Role. The model's InvalidRequest error is a client error with httpError 400 and documents itself as "A parameter or header in your request isn't valid. For details, see the description of this API operation." The rule that an annotation table being DISABLED may not simultaneously have its encryption configuration changed is documented for the operation (https://docs.aws.amazon.com/AmazonS3/latest/API/API_UpdateBucketMetadataAnnotationTableConfiguration.html) and is what the recording grades: AWS answers HTTP 400, code InvalidRequest, message — fixed text, no variable parts at all — "When you're disabling an annotation table, you can't change its encryption configuration. To disable the annotation table, remove the encryption configuration from the request, and then try again." The request is rejected whole: the bucket's AnnotationTableConfigurationResult is unchanged, and the identical disable sent WITHOUT EncryptionConfiguration is then accepted and leaves ConfigurationState DISABLED with the journal table still ACTIVE.

Emulator: the request IS refused with code InvalidRequest, but the message is the placeholder sentence "Request invalid". Replay: AssertionError: disabling with an encryption setting answered ('InvalidRequest', 'Request invalid').

Why: a client that distinguishes the several InvalidRequest conditions of this operation by message — or an operator reading a CLI/SDK error — is told only that the request was invalid. AWS's sentence names the offending combination and the remedy ("remove the encryption configuration from the request"), so a caller cannot work out from the emulator which member to drop, and any test or tool that asserts on AWS's documented sentence fails against the emulator.

Fix: the refusal path of UpdateBucketMetadataAnnotationTableConfiguration's validation, in services/service-com-amazonaws-s3-amazons3/src/ops/update_bucket_metadata_annotation_table_configuration.rs — the branch that detects ConfigurationState == DISABLED together with a present EncryptionConfiguration must raise InvalidRequest carrying AWS's fixed sentence rather than falling through to a generic InvalidRequest message. The rest of the behaviour the check grades (the refused update changing nothing, and the plain disable being accepted) is not reported as diverging.

Traces: s3.annotation-table-disable-with-encryption-rejected (behavioural check, group metadata-configuration; the assertion is at check_s3_annotation_table_disable_with_encryption_rejected.py line 125).

=== Cause 2 of 2: the object-annotation operations refuse a directory bucket with a message the emulator invents ("Annotations are not supported for S3 directory buckets.") instead of AWS's "This bucket does not support Object Annotation." ===
Failing check id: s3.directory-bucket-object-annotations-rejected

AWS: PutObjectAnnotation / GetObjectAnnotation / ListObjectAnnotations / DeleteObjectAnnotation are modeled on /{Bucket}/{Key+}?annotation. The operation documentation carried into this repo's own handler header (services/service-com-amazonaws-s3-amazons3/src/ops/put_object_annotation.rs lines 55-57) states: "Annotations are not supported by the following features: S3 Inventory Reports, API Gateway, S3 Storage Lens, Amazon S3 File Gateway, Amazon FSx, S3 on Outposts, and S3 Express One Zone (directory buckets)." The recorded refusal for a directory bucket (a `...--<zone-id>--x-s3` name) is HTTP 501 with code NotImplemented and the message — fixed text, no variable parts — "This bucket does not support Object Annotation.", returned identically by all four annotation operations, with the addressed object left intact and the same annotation still landing normally on a general-purpose bucket.

Emulator: the status (501) and code (NotImplemented) are right, but the message is the emulator's own wording. Replay: AssertionError: PutObjectAnnotation on a directory bucket gave ('NotImplemented', 'Annotations are not supported for S3 directory buckets.', 501). The check asserts the same tuple for Get/List/DeleteObjectAnnotation, so the identical wording defect is expected on all four once PutObjectAnnotation is corrected — the check stops at the first.

Why: AWS's sentence is bucket-capability phrased ("This bucket does not support Object Annotation.") and is the string clients and tests match on; the emulator's substitutes a feature-phrased sentence of its own. A caller that branches on, logs, or asserts the documented refusal text behaves differently against the emulator than against AWS even though the code and status agree.

Fix: the directory-bucket guard shared by the four annotation handlers in services/service-com-amazonaws-s3-amazons3/src/ops/ (put_object_annotation.rs, get_object_annotation.rs, list_object_annotations.rs, delete_object_annotation.rs) — the NotImplemented it raises must carry AWS's fixed sentence. Nothing else about the refusal (status, code, leaving the object untouched, the general-purpose positive control) is reported as diverging.

Traces: s3.directory-bucket-object-annotations-rejected (behavioural check, group directory-bucket-annotations; the assertion is at check_s3_directory_bucket_object_annotations_rejected.py line 109).

## Evidence
Cause 1 — s3.annotation-table-disable-with-encryption-rejected
Request: UpdateBucketMetadataAnnotationTableConfiguration on a general-purpose bucket that already has a metadata configuration with an ACTIVE journal table, body AnnotationTableConfiguration={"ConfigurationState": "DISABLED", "EncryptionConfiguration": {"SseAlgorithm": "AES256"}}.
Expected (recorded AWS): HTTP 400, Error.Code = "InvalidRequest", Error.Message = "When you're disabling an annotation table, you can't change its encryption configuration. To disable the annotation table, remove the encryption configuration from the request, and then try again." (the whole sentence is fixed text; it interpolates nothing from the request or from state).
Actual (emulator): Error.Code = "InvalidRequest", Error.Message = "Request invalid".
Replay line: AssertionError: disabling with an encryption setting answered ('InvalidRequest', 'Request invalid')  (check_s3_annotation_table_disable_with_encryption_rejected.py, line 125).

Cause 2 — s3.directory-bucket-object-annotations-rejected
Request: PutObjectAnnotation (then GetObjectAnnotation, ListObjectAnnotations, DeleteObjectAnnotation) addressed at a key in an S3 Express One Zone directory bucket (name of the form <stem>--<zone-id>--x-s3, created with CreateBucketConfiguration.Location.Type=AvailabilityZone and Bucket.Type=Directory).
Expected (recorded AWS): HTTP 501, Error.Code = "NotImplemented", Error.Message = "This bucket does not support Object Annotation." (entirely fixed text — no bucket name, key or annotation name is interpolated), for each of the four operations.
Actual (emulator): HTTP 501, Error.Code = "NotImplemented", Error.Message = "Annotations are not supported for S3 directory buckets."
Replay line: AssertionError: PutObjectAnnotation on a directory bucket gave ('NotImplemented', 'Annotations are not supported for S3 directory buckets.', 501)  (check_s3_directory_bucket_object_annotations_rejected.py, line 109).

In both causes the HTTP status and the error code already match AWS; only the message text diverges, and the message is a requirement.

## Steps to Reproduce
Cause 1 (s3.annotation-table-disable-with-encryption-rejected):
1. CreateBucket a general-purpose bucket (add CreateBucketConfiguration.LocationConstraint outside us-east-1).
2. CreateBucketMetadataConfiguration with MetadataConfiguration={"JournalTableConfiguration": {"RecordExpiration": {"Expiration": "ENABLED", "Days": 7}}}.
3. Poll GetBucketMetadataConfiguration until MetadataConfigurationResult.JournalTableConfigurationResult.TableStatus == "ACTIVE"; note AnnotationTableConfigurationResult.
4. Call UpdateBucketMetadataAnnotationTableConfiguration with AnnotationTableConfiguration={"ConfigurationState": "DISABLED", "EncryptionConfiguration": {"SseAlgorithm": "AES256"}}.
5. Observe HTTP 400 / InvalidRequest with Message "Request invalid"; AWS returns the sentence "When you're disabling an annotation table, you can't change its encryption configuration. To disable the annotation table, remove the encryption configuration from the request, and then try again."

Cause 2 (s3.directory-bucket-object-annotations-rejected):
1. CreateBucket a general-purpose bucket (positive control) and an S3 Express One Zone directory bucket named <stem>--<zone-id>--x-s3 with CreateBucketConfiguration={"Location": {"Type": "AvailabilityZone", "Name": <zone-id>}, "Bucket": {"Type": "Directory", "DataRedundancy": "SingleAvailabilityZone"}} (any zone id that hosts S3 Express One Zone in the region).
2. PutObject the same key into both buckets.
3. PutObjectAnnotation against the general-purpose bucket — it is stored and reads back (control passes).
4. PutObjectAnnotation against the directory bucket; repeat with GetObjectAnnotation, ListObjectAnnotations and DeleteObjectAnnotation.
5. Observe HTTP 501 / NotImplemented with Message "Annotations are not supported for S3 directory buckets."; AWS returns "This bucket does not support Object Annotation." for every one of the four.
