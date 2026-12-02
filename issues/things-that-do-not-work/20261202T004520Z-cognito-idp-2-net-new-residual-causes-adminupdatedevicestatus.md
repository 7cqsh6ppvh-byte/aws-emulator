Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp.admin-update-device-status-under-a-name-other-than-the-owner-rejected cognito-idp.replica-region-refuses-password-and-device-writes-the-primary-accepts
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp.admin-update-device-status-under-a-name-other-than-the-owner-rejected|run#18|AssertionError|assert unknown == _NO_DEVICE, f"an unknown username on the owner's device answered {unknown!r}"
Issue-Key: cognito-idp.replica-region-refuses-password-and-device-writes-the-primary-accepts|_refusal#32|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {answer!r}")
Issue-Commit: d33f9669607e6bbf12c37aad8245eaf7bc4a56ae

# cognito-idp: 2 net-new residual causes — AdminUpdateDeviceStatus resolves the username before the device key, and ChangePassword is served in an active replica Region

> _Note: this issue was identified against the code base at commit `d33f9669607e6bbf12c37aad8245eaf7bc4a56ae`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AdminUpdateDeviceStatus

## Description
Two net-new behavioral causes in cognito-idp. Both checks are listed in the Issue-Trace-Ids of the open issue 20261128T150754Z-cognito-idp-auth-flow-gating-device-tracking-and.md, but that issue's replay keys for them are earlier assertions (`assert status_before == "remembered"` and `assert before == "not_remembered"`) that now PASS — the device remembered-status state it described is being recorded. Neither check is marked OWNED by the replay report, and the divergences below are at later assertions and at operations that issue never named (AdminUpdateDeviceStatus's unknown-username refusal class, and ChangePassword / AdminUpdateDeviceStatus in an ACTIVE replica Region — its Cause 9 enumerated AdminUpdateUserAttributes, AdminDeleteUserAttributes, DeleteUserAttributes, AdminForgetDevice, AdminSetUserMFAPreference, AdminSetUserPassword, AdminRespondToAuthChallenge and GetClientToken, in an INACTIVE/secondary replica). So these are filed as net-new causes, with that issue named as related.

Cause 1 of 2: AdminUpdateDeviceStatus resolves Username before the device key, so a name that does not own the key is refused as a missing USER instead of a missing DEVICE.
AWS: AdminUpdateDeviceStatus takes UserPoolId, Username and DeviceKey (Smithy: AdminUpdateDeviceStatus, input members UserPoolId/Username/DeviceKey all @required; modeled errors include both ResourceNotFoundException (httpError 404) and UserNotFoundException (httpError 404)). The device key is resolved in the scope of the named user, so a key that is not that user's device — whether the name is unknown to the pool or belongs to another real user of the same pool — is refused 404 ResourceNotFoundException with the message 'Device does not exist.' The fixed text of that message is the whole sentence; it carries no value from the request. The username check is NOT removed: the user-scoped read AdminListDevices for the same unknown name is still refused 404 UserNotFoundException 'User does not exist.' (fixed text, no request values), which is how the recording proves the name really is unknown to the pool. A refused update must change nothing: the owner's device keeps its dev:device_remembered_status and its DeviceLastModifiedDate, and the other user still lists no devices.
Emulator: AdminUpdateDeviceStatus for a username unknown to the pool answers ('UserNotFoundException', 'User does not exist.') — it resolves the Username first and never reaches the device-key lookup. Because the first refusal already diverges, the sibling case (another EXISTING user of the same pool naming the owner's device key, which AWS also refuses ResourceNotFoundException 'Device does not exist.') is not reached in this replay and is covered by the same ordering defect.
Why: a client that distinguishes 'this device is not yours / no longer exists' (retry by re-enrolling the device) from 'this user does not exist' (stop, the account is gone) branches the wrong way, and the refusal leaks whether a username exists in the pool on a device-scoped write — the opposite of AWS's device-first resolution.
Fix: the refusal ordering and error class of the AdminUpdateDeviceStatus handler — resolve the (Username, DeviceKey) device record and refuse ResourceNotFoundException 'Device does not exist.' when no such device exists for that name, instead of refusing on username resolution; leave AdminListDevices' UserNotFoundException path as it is.
Traces: cognito-idp.admin-update-device-status-under-a-name-other-than-the-owner-rejected.

Cause 2 of 2: an ACTIVE replica Region serves ChangePassword (and AdminUpdateDeviceStatus) instead of refusing the write the primary owns.
AWS: an active multi-Region user-pool replica serves reads with a primary-issued access token (GetUser answers the user's Username and sub), but user-credential and device writes are only available in the primary Region. ChangePassword and AdminUpdateDeviceStatus in the replica Region are refused 400 OperationNotEnabledException with the message 'This operation is not enabled in this region for this User Pool' (Smithy: ChangePassword and AdminUpdateDeviceStatus both model OperationNotEnabledException, httpError 400, documented as 'thrown when an operation is not available in the current region or for the current user pool configuration. This can occur when attempting to perform operations that are not supported in secondary replica regions.'). The message is fixed text in full; it carries no value from the request. The refusal changes nothing: the old password still signs in, the proposed one is still refused NotAuthorizedException 'Incorrect username or password.', and the device's dev:device_remembered_status is unchanged — while the identical calls against the primary Region take effect.
Emulator: ChangePassword against the replica Region's cognito-idp endpoint answers HTTP 200 with an empty body (only ResponseMetadata), i.e. the password change is accepted in a Region AWS refuses it in. The AdminUpdateDeviceStatus leg of the same check is reached only after this one and is the same gap.
Why: a multi-Region deployment cannot rely on a replica being read-only. A credential write that lands in the replica diverges from the primary's state, so the same user has two different passwords depending on which Region a client hit, and no error ever tells the client the Region could not own the write.
Fix: the replica/Region gate in the user-pool write path must cover the token-authenticated self-service credential writes and the device-status write (ChangePassword, AdminUpdateDeviceStatus), not only the attribute/MFA/password-admin writes, and must raise OperationNotEnabledException with AWS's sentence while leaving reads (GetUser) served.
Traces: cognito-idp.replica-region-refuses-password-and-device-writes-the-primary-accepts.

## Evidence
Cause 1 — check cognito-idp.admin-update-device-status-under-a-name-other-than-the-owner-rejected, assertion `assert unknown == _NO_DEVICE` where `_NO_DEVICE = ("ResourceNotFoundException", "Device does not exist.")`:
  AssertionError: an unknown username on the owner's device answered ('UserNotFoundException', 'User does not exist.')
Expected: 404 ResourceNotFoundException, message 'Device does not exist.' Actual: 404 UserNotFoundException, message 'User does not exist.' The same check's later leg expects AdminListDevices for that same unknown name to answer ('UserNotFoundException', 'User does not exist.'), so the username class is correct for the user-scoped read and wrong only for the device-scoped write.

Cause 2 — check cognito-idp.replica-region-refuses-password-and-device-writes-the-primary-accepts, assertion at `refused_password = _refusal(lambda: idp_away.change_password(...))`:
  AssertionError: the call was expected to be refused but returned {'ResponseMetadata': {'HTTPStatusCode': 200, 'HTTPHeaders': {'content-type': 'application/x-amz-json-1.1', 'content-length': '2', ...}, 'RetryAttempts': 0}}
Expected: 400 OperationNotEnabledException, message 'This operation is not enabled in this region for this User Pool'. Actual: HTTP 200, empty JSON body. (The request id, date and host in the captured metadata are per-run values and are not part of the requirement.) The same expectation applies to the AdminUpdateDeviceStatus call immediately after it in the check, and the check then asserts the primary Region accepts both.

## Steps to Reproduce
Cause 1:
1. CreateUserPool with DeviceConfiguration={ChallengeRequiredOnNewDevice: false, DeviceOnlyRememberedOnUserPrompt: true}; CreateUserPoolClient with ExplicitAuthFlows=[ALLOW_ADMIN_USER_PASSWORD_AUTH, ALLOW_REFRESH_TOKEN_AUTH].
2. AdminCreateUser two users (an owner and another user); AdminSetUserPassword the owner Permanent=true.
3. AdminInitiateAuth ADMIN_USER_PASSWORD_AUTH as the owner, take NewDeviceMetadata.DeviceKey, then ConfirmDevice with that key.
4. AdminUpdateDeviceStatus(UserPoolId, Username=<owner>, DeviceKey, DeviceRememberedStatus='remembered') — succeeds.
5. AdminUpdateDeviceStatus with Username=<a name never created in the pool> and the owner's DeviceKey: observe UserNotFoundException 'User does not exist.' where AWS answers 404 ResourceNotFoundException 'Device does not exist.'
6. Repeat step 5 with Username=<the other, existing user>: AWS answers the same ResourceNotFoundException 'Device does not exist.'
7. AdminListDevices with the unknown name must still answer 404 UserNotFoundException 'User does not exist.', and AdminGetDevice for the owner must show dev:device_remembered_status still 'remembered' with an unmoved DeviceLastModifiedDate.

Cause 2:
1. Create a multi-Region KMS key replicated to a second Region; CreateUserPool (UserPoolTier=ESSENTIALS, KeyConfiguration CUSTOMER_MANAGED_KEY, device tracking on) in the home Region.
2. CreateUserPoolClient, AdminCreateUser, AdminSetUserPassword, AdminInitiateAuth ADMIN_USER_PASSWORD_AUTH; keep the AccessToken and NewDeviceMetadata.DeviceKey; ConfirmDevice.
3. CreateUserPoolReplica for the second Region and UpdateUserPoolReplica Status=ACTIVE; wait until ListUserPoolReplicas reports ACTIVE.
4. Against the replica Region's cognito-idp endpoint, call GetUser with the primary-issued AccessToken — it should answer the user's Username and sub.
5. Against the same replica endpoint, call ChangePassword(AccessToken, PreviousPassword, ProposedPassword): observe HTTP 200 where AWS answers 400 OperationNotEnabledException 'This operation is not enabled in this region for this User Pool'.
6. Against the same replica endpoint, call AdminUpdateDeviceStatus(UserPoolId, Username, DeviceKey, DeviceRememberedStatus='remembered'): the same refusal is expected.
7. In the primary Region, confirm the old password still signs in, the proposed one does not, and the device status is unchanged; then run the identical ChangePassword and AdminUpdateDeviceStatus there and confirm both take effect.
