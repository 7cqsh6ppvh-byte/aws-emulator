Issue-Source: trace-sweep-divergence
Issue-Trace: cognito-idp-admin-list-devices-limit-range
Issue-Step: task#7
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cognito-idp-admin-list-devices-limit-range cognito-idp-admin-update-device-status-device-key-pattern cognito-idp-admin-update-device-status-remembered-enum cognito-idp-confirm-device-after-forget-and-deletion
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp|AdminListDevices|2xx->2xx|$.Devices[*].DeviceAttributes[*]
Issue-Key: cognito-idp|AdminGetDevice|2xx->2xx|$.Device.DeviceAttributes[Name="dev:device_remembered_status"]
Issue-Key: cognito-idp|AdminGetDevice|2xx->2xx|$.Device.DeviceAttributes[Name="device_status"]
Issue-Key: cognito-idp|AdminGetDevice|2xx->2xx|$.Device.DeviceAttributes[*]
Issue-Key: cognito-idp|GetDevice|2xx->2xx|$.Device.DeviceAttributes[*]
Issue-Commit: ea897784f02eb69bf7d54f9423044516cc9cafdb

# cognito-idp device records omit every DeviceAttributes entry past the first

> _Note: this issue was identified against the code base at commit `ea897784f02eb69bf7d54f9423044516cc9cafdb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AdminListDevices

## Description
This bundle carries 4 CAUSES, one per device read path. They share a root cause - the device record's DeviceAttributes projection is built with only its first entry - but each operation's projection must be closed.

SHARED AWS BEHAVIOR. Smithy: DeviceType.DeviceAttributes -> AttributeListType (a list of AttributeType {Name, Value}), documented as 'Metadata about a user's device, like name and last-access source IP.' AWS populates it with the device-tracking metadata set: device_status ('valid'), last_ip_used (the source IP of the confirming request), dev:device_owner ('<sub>.<userPoolId>'), dev:device_arn ('arn:aws:cognito-idp:<region>:<accountId>:owner/<sub>.<userPoolId>/device/<deviceKey>'), dev:device_remembered_status ('remembered' or 'not_remembered', per the AdminUpdateDeviceStatus call) and dev:device_sdk, in addition to the first entry the emulator does serve. The attribute NAMES and the 'valid'/'remembered'/'not_remembered' values are fixed text; the IP, sub, pool id, device key, region and account id are values from the request and the emulator's own state, and the dev:device_arn template is the requirement, not any one recorded ARN.

SHARED WHY. Device tracking is read through these attributes: a client cannot tell whether a device is remembered, cannot show the last access IP, and cannot build the device ARN for policy or audit use. dev:device_remembered_status in particular is the only way to observe the effect of AdminUpdateDeviceStatus, so that operation becomes unverifiable.

Cause 1 of 4: AdminListDevices.
AWS: Devices[].DeviceAttributes carries device_status, last_ip_used, dev:device_owner, dev:device_arn, dev:device_remembered_status and dev:device_sdk alongside the first entry; HTTP 200.
Emulator: HTTP 200 with $.Devices[0].DeviceAttributes[1] through [6] absent.
Fix: AdminListDevices' response serializer / the shared device-record projection in state.
Traces: cognito-idp-admin-list-devices-limit-range#task#7 (also #task#8, #task#11).

Cause 2 of 4: AdminGetDevice - device_status and dev:device_remembered_status absent.
AWS: Device.DeviceAttributes contains {Name:'device_status', Value:'valid'} and {Name:'dev:device_remembered_status', Value:'not_remembered'}; HTTP 200.
Emulator: HTTP 200 with both entries absent.
Fix: AdminGetDevice's response serializer.
Traces: cognito-idp-admin-update-device-status-device-key-pattern#task#10 (also #task#12).

Cause 3 of 4: AdminGetDevice after AdminUpdateDeviceStatus - the whole metadata set absent.
AWS: Device.DeviceAttributes carries device_status, last_ip_used, dev:device_owner, dev:device_arn, dev:device_remembered_status (here 'remembered', reflecting the preceding AdminUpdateDeviceStatus) and dev:device_sdk; HTTP 200.
Emulator: HTTP 200 with $.Device.DeviceAttributes[1] through [6] absent, so the remembered transition is unobservable.
Fix: AdminGetDevice's response serializer and the device-status state write.
Traces: cognito-idp-admin-update-device-status-remembered-enum#task#8 (also #task#11, #task#13).

Cause 4 of 4: GetDevice (the self-service read).
AWS: Device.DeviceAttributes contains {Name:'device_status', Value:'valid'} and {Name:'last_ip_used', Value:<source IP>}; HTTP 200.
Emulator: HTTP 200 with both entries absent.
Fix: GetDevice's response serializer.
Traces: cognito-idp-confirm-device-after-forget-and-deletion#task#10.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout. All four causes are HTTP 200 on both sides; the divergence is missing DeviceAttributes entries.

Cause 1 (representative, cognito-idp-admin-list-devices-limit-range#task#7):
  $.Devices[0].DeviceAttributes[1] missing - expected {'Name': 'device_status', 'Value': 'valid'}
  $.Devices[0].DeviceAttributes[2] missing - expected {'Name': 'last_ip_used', 'Value': <shaped>}
  $.Devices[0].DeviceAttributes[3] missing - expected {'Name': 'dev:device_owner', 'Value': '<sub>.<userPoolId>'}
  $.Devices[0].DeviceAttributes[4] missing - expected {'Name': 'dev:device_arn', 'Value': 'arn:aws:cognito-idp:<region>:<accountId>:owner/<sub>.<userPoolId>/device/<deviceKey>'}
  $.Devices[0].DeviceAttributes[5] missing - expected {'Name': 'dev:device_remembered_status', 'Value': 'not_remembered'}
  $.Devices[0].DeviceAttributes[6] missing - expected {'Name': 'dev:device_sdk', 'Value': <shaped>}

Cause 2 (cognito-idp-admin-update-device-status-device-key-pattern#task#10): $.Device.DeviceAttributes[Name="device_status"] and [Name="dev:device_remembered_status"] both missing.
Cause 3 (cognito-idp-admin-update-device-status-remembered-enum#task#8): $.Device.DeviceAttributes[1]..[6] missing, with dev:device_remembered_status expected as 'remembered' after the status update.
Cause 4 (cognito-idp-confirm-device-after-forget-and-deletion#task#10): $.Device.DeviceAttributes[1] (device_status 'valid') and [2] (last_ip_used) missing.

Smithy cross-check: DeviceType.DeviceAttributes -> AttributeListType, doc 'Metadata about a user's device, like name and last-access source IP.' The recorded subs, pool ids, device keys, IPs and ARNs are the fixture's values filling the templates described above.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Cause 1: replay cognito-idp-admin-list-devices-limit-range step task#7 - confirm a device, then AdminListDevices; expect seven DeviceAttributes entries including device_status, last_ip_used, dev:device_owner, dev:device_arn, dev:device_remembered_status and dev:device_sdk.
3. Cause 2: replay cognito-idp-admin-update-device-status-device-key-pattern step task#10 (AdminGetDevice).
4. Cause 3: replay cognito-idp-admin-update-device-status-remembered-enum step task#8 - AdminUpdateDeviceStatus to 'remembered', then AdminGetDevice; expect dev:device_remembered_status 'remembered'.
5. Cause 4: replay cognito-idp-confirm-device-after-forget-and-deletion step task#10 (GetDevice).
