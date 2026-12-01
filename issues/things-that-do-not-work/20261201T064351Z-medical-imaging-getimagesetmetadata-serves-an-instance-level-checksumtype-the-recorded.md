Issue-Source: trace-sweep-divergence
Issue-Trace: medical-imaging-dicom-import-job-yields-searchable-image-set
Issue-Step: task#12
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: medical-imaging-dicom-import-job-yields-searchable-image-set
Issue-Shape-Id: com.amazonaws.medicalimaging#AHIGatewayService
Issue-Key: medical-imaging|GetImageSetMetadata|2xx->2xx|$.Study.Series.1.2.826.0.1.3680043.10.511.1.3.Instances.1.2.826.0.1.3680043.10.511.1.1.ChecksumType
Issue-Commit: a76ea4c1f90c165fc9e823db1b2a580dc9bcf16e

# GetImageSetMetadata serves an instance-level ChecksumType the recorded metadata document does not carry

> _Note: this issue was identified against the code base at commit `a76ea4c1f90c165fc9e823db1b2a580dc9bcf16e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetImageSetMetadata

## Description
Cause 1 of 1: the aggregated DICOM metadata document GetImageSetMetadata serves for an image set produced by a completed DICOM import diverges from the recorded AWS HealthImaging document at exactly one leaf — the per-SOP-instance `ChecksumType` member that sits at the INSTANCE level beside `ImageFrames` (replay path `$.Study.Series.<SeriesInstanceUID>.Instances.<SOPInstanceUID>.ChecksumType`).

AWS: recorded behavior only. The operation's only body member is `imageSetMetadataBlob` — Smithy: GetImageSetMetadataResponse.imageSetMetadataBlob, required, httpPayload, streaming blob, documented only as the blob containing the aggregated metadata information for the image set; `contentType`/`contentEncoding` are HTTP headers (smithy_query query="operation" operation="GetImageSetMetadata", model services/service-com-amazonaws-medicalimaging-ahigatewayservice/smithy-model/com-amazonaws-medicalimaging-ahigatewayservice.json). The model therefore says nothing about the JSON inside the blob, and the recording is the only authority for its shape. HTTP status is 200 on both sides and every other key of the document matched on replay — the whole Patient -> Study -> Series -> Instances hierarchy, the instance DICOM attributes and DICOMVRs, and each ImageFrames entry including `PixelDataChecksumFromBaseToFullResolution` (Width/Height/Checksum), `FrameSizeInBytes` and the Min/MaxPixelValue pair. Because the frame `Checksum` values themselves matched, the recorded checksums are the same quantities the emulator computes; the two documents disagree only about the `ChecksumType` member at the instance level, which the recorded document does not carry with the emulator's value.

Emulator: it unconditionally adds that member for every instance that produced at least one frame checksum. services/service-com-amazonaws-medicalimaging-ahigatewayservice/src/ops/get_image_set_metadata.rs, the `if checksummed` branch (lines 350-361), inserts `"ChecksumType": "CRC32"` into the instance object beside `ImageFrames`; the constant is PIXEL_DATA_CHECKSUM_TYPE = "CRC32" in src/state/dicom_instance.rs line 35, chosen because the frame checksum is computed with crc32fast (src/state/dicom_instance.rs, pixel_data_checksum). The replay verdict is `mismatch` with detail `...ChecksumType: value_mismatch (expected None, got None)`; both sides render as `None` because the comparator's dotted JSON path cannot address DICOM UID keys (the UIDs contain dots themselves), so the rendered values are not usable evidence — the diverging leaf path is.

Why: a client that parses the aggregated metadata document to learn how the pixel-data checksums it reads were computed is handed a member AWS does not place at that path. Code that branches on the presence of an instance-level ChecksumType (verifying a frame checksum, or round-tripping/hashing the document it read) behaves differently against the emulator than against AWS, and any byte- or structure-level comparison of the document picks up a member the real service never emitted.

Fix: the metadata-document builder for this operation — the instance-level object assembled in src/ops/get_image_set_metadata.rs (the `checksummed` branch). The document must carry at the instance level exactly what the recorded aggregated metadata document carries and nothing more; if the checksum algorithm is to be named at all, it belongs where the recording places it, not added at the instance level by the emulator's own choice. No status, header or error behavior is involved — the 200 and both the contentType and contentEncoding headers matched.

Note on existing issues: this is a REGRESSION of the resolved issue 20261114T151917Z-medical-imaging-getimagesetmetadata-aggregated-document-diverges-at-the-sop-instance.md, which carried this same replay key and is marked fixed, yet the step still diverges and the emulator still writes the member. The only open medical-imaging issue (20261130T004410Z-medical-imaging-4-refusal-fidelity-defects-getimageset-serves.md) covers refusal fidelity for GetImageSet/GetImageFrame/ListDatastores and does not carry this replay key or this document-content divergence.

## Evidence
Replay of corpus simparity-wire-aws-v1 (38 steps, 37 passed, 1 mismatched, score 97.4%, emulator_up=true, bootstrap_signal=false).
Fixture medical-imaging-dicom-import-job-yields-searchable-image-set, step task#12, service medical-imaging, operation GetImageSetMetadata, verdict mismatch, stub_path empty, owned_by empty.
Expected status 200, actual status 200 — the divergence is inside the gzipped aggregated metadata JSON body.
Replay detail, verbatim: "$.Study.Series.1.2.826.0.1.3680043.10.511.1.3.Instances.1.2.826.0.1.3680043.10.511.1.1.ChecksumType: value_mismatch (expected None, got None)".
divergence_key, verbatim: "service=medical-imaging|GetImageSetMetadata|status=200->200|keys=$.Study.Series.1.2.826.0.1.3680043.10.511.1.3.Instances.1.2.826.0.1.3680043.10.511.1.1.ChecksumType".
The two `None` renderings are the comparator failing to re-address a path whose segments are dotted DICOM UIDs; the DICOM UIDs quoted above are this recording's identifiers and are not part of the requirement — the requirement concerns the ChecksumType member at the instance level of every SOP instance.
Emulator side: src/ops/get_image_set_metadata.rs lines 350-361 write instance["ChecksumType"] = "CRC32" whenever the instance has at least one frame checksum; src/state/dicom_instance.rs line 35 defines PIXEL_DATA_CHECKSUM_TYPE = "CRC32".
Model side: GetImageSetMetadata output = imageSetMetadataBlob (required, streaming blob, httpPayload) + contentType/contentEncoding headers; the document's internal members are unmodelled, hence "recorded behavior only".
No other step in the corpus diverged, so nothing else about this image set's metadata differs.

## Steps to Reproduce
1. Replay fixture medical-imaging-dicom-import-job-yields-searchable-image-set (replay_wire_corpus) and inspect step task#12 — it reports verdict mismatch on the GetImageSetMetadata body while the status is 200 on both sides.
2. By hand: POST /datastore to create a data store and poll GetDatastore until ACTIVE; POST /startDICOMImportJob/datastore/{datastoreId} against a DICOM P10 input prefix and poll GetDICOMImportJob until COMPLETED; SearchImageSets to obtain the image set the import produced.
3. POST /datastore/{datastoreId}/imageSet/{imageSetId}/getImageSetMetadata, gunzip the payload and parse the JSON.
4. Inspect Study.Series.<SeriesInstanceUID>.Instances.<SOPInstanceUID>: the emulator's instance object carries "ChecksumType": "CRC32" beside "ImageFrames"; the recorded AWS document for the same image set does not carry that value at that path.
