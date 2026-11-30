Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 4ffea978413da387e8675aebc3450bc5624aca25

# UpdateNotificationConfiguration never answers the NoDataRetentionException it declares for a stream retaining zero hours

_Filed: 2026-11-30T23:30:23Z_
_Operation: UpdateNotificationConfiguration | Class: error-response_

> _Note: this issue was identified against the code base at commit `4ffea978413da387e8675aebc3450bc5624aca25`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The operation declares `NoDataRetentionException` (HTTP 400), documented as the failure for a stream whose data retention in hours is zero. The handler never reads `data_retention_in_hours`, so the modelled failure is unreachable and a stream created with `DataRetentionInHours: 0` stores a notification configuration with 200. The same decision is already implemented in this crate by `UpdateMediaStorageConfiguration`, using the crate's own `ZERO_DATA_RETENTION_MESSAGE`, so this handler skips a rule the crate has.

## Evidence

Model (smithy_query query="doc" shape="NoDataRetentionException"): "The Stream data retention in hours is equal to zero." — and smithy_query(query="operation", operation="UpdateNotificationConfiguration") lists `{"shape": "NoDataRetentionException", "errorKind": "client", "httpError": 400}`.

Sibling that implements it, src/ops/update_media_storage_configuration.rs:230-241: `if stream.data_retention_in_hours <= 0 { return Err(UpdateMediaStorageConfigurationErrorModeled::NoDataRetentionException(NoDataRetentionException { message: Some(crate::state::ZERO_DATA_RETENTION_MESSAGE.to_string()) }).into()); }`.

The handler, src/ops/update_notification_configuration.rs:173-199, resolves the stream, checks only `if !stream.is_active()`, then writes `stream.notification_configuration = input.notification_configuration;` — `data_retention_in_hours` and `NoDataRetentionException` appear nowhere in the file.

Test coverage: the notification-configuration rows in tests/all/stream_configuration.rs (e.g. :1298, :1358) all create streams with `DataRetentionInHours: 24`; tests/all/stream_configuration.rs:908-913 pins the error only for the media-storage path.

## Steps to Reproduce

1. POST /createStream {"StreamName":"zero-retention-notify","DataRetentionInHours":0}; poll /describeStream until ACTIVE.
2. POST /updateNotificationConfiguration {"StreamName":"zero-retention-notify","NotificationConfiguration":{"Status":"ENABLED","DestinationConfig":{"Uri":"arn:aws:sns:us-east-1:000000000000:kvs"}}} — observe 200 instead of 400 NoDataRetentionException.
3. POST /describeNotificationConfiguration for the same stream — the configuration is stored on a stream that persists nothing.
