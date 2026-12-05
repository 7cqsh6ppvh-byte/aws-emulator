Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp.confirm-device-sign-bit-verifier-rejected cognito-idp.admin-initiate-auth-mfa-required-without-phone-rejected cognito-idp.delete-user-attributes-in-replica-region-rejected cognito-idp.replica-region-refuses-password-and-device-writes-the-primary-accepts
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp.confirm-device-sign-bit-verifier-rejected|_refusal#15|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {answer!r}")
Issue-Key: cognito-identity-provider|AdminInitiateAuth|InvalidParameterException
Issue-Key: cognito-idp.delete-user-attributes-in-replica-region-rejected|_refusal#33|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {result!r}")
Issue-Key: cognito-idp.replica-region-refuses-password-and-device-writes-the-primary-accepts|run#22|AssertionError|assert before == "not_remembered", f"a device confirmed without a prompt answer reads {before!r}"
Issue-Related: 20261128T150754Z-cognito-idp-auth-flow-gating-device-tracking-and.md

# cognito-idp: four causes of the auth-flow / device / replica issue are not resolved yet (3 causes)

> _Re-filed from `issues/things-that-now-work/20261128T150754Z-cognito-idp-auth-flow-gating-device-tracking-and.md`, whose other causes are fixed and whose units pass. These four keys still fail, so they are recorded here rather than as working. Each one is now REFUSED where the recording refuses it; what still diverges is named below._

## Operation
ConfirmDevice, AdminInitiateAuth, DeleteUserAttributes

## Description

Cause 1 of 3: the sentence `ConfirmDevice` refuses a device password verifier spelled as a negative number with.

`ConfirmDevice` now refuses such a verifier `InvalidParameterException`, in the family this operation words its credential refusals with ("Invalid device credentials given, …"), and the recorded check compares the message as well. The recording does not disclose what that message is, so the detail after the comma is this emulator's own ("invalid password verifier") and the unit still fails on that comparison alone. A later recording that discloses the sentence settles it.

Cause 2 of 3: the sentence a sign-in is refused with when the pool REQUIRES MFA and offers no method its user can set up.

A pool that requires a second factor, offers only the SMS method and has a user with no phone number has no challenge that would complete a sign-in: the setup challenge is answered by registering a factor, and a phone number is not something that challenge can add. Such a sign-in is now refused `InvalidParameterException` carrying the sentence Amazon Cognito words that configuration with ("SMS configuration and Auto verification for phone_number are required when MFA is required/optional"), raised where the sign-in needs it rather than where the pool is written. The recorded check compares against a message it does not disclose, so the wording of this refusal is unverified.

Cause 3 of 3: one further call each of two replica-Region fixtures is still served where the recording refuses it.

Every user-state write the two fixtures name is now refused in a Region holding only a secondary replica — attributes (administrative and self-service), passwords, devices, MFA preferences, password resets, attribute verification, the user profile itself — along with the administrative challenge response and the machine-to-machine grant. Each fixture still expects ONE further call refused there, and its divergence names only "the call was expected to be refused", so which operation it is cannot be read off the recording: the next fixer should widen the rule to the remaining calls that create or change a user's state (self-service and administrative sign-out, software-token association and verification, passkey registration, group membership, sign-up and its confirmation) and check each against the recording.

## Rule
A Region holding only a secondary replica of a user pool serves no call that creates or changes a user's own stored state, and an HTTP status, an error code and an error message are each a requirement of the operation that answers them.
