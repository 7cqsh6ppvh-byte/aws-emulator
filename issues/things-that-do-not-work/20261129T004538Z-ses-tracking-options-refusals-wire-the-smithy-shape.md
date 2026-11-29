Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ses.configuration-set-tracking-options-lifecycle-with-verified-domain ses.tracking-options-delete-on-unset-set-fails ses.update-configuration-set-tracking-options-missing-tracking-options-rejected ses.update-configuration-set-tracking-options-unknown-configuration-set-rejected
Issue-Shape-Id: com.amazonaws.ses#SimpleEmailService
Issue-Key: ses.configuration-set-tracking-options-lifecycle-with-verified-domain|run#17|AssertionError|assert dup == expected_dup, (
Issue-Key: ses.tracking-options-delete-on-unset-set-fails|run#6|AssertionError|assert err == (
Issue-Key: ses.update-configuration-set-tracking-options-missing-tracking-options-rejected|run#9|AssertionError|assert delete_code == (
Issue-Key: ses.update-configuration-set-tracking-options-unknown-configuration-set-rejected|run#14|AssertionError|assert real_delete_code == (
Issue-Commit: 02fc915b5427575d53aa23db1844eac75d97641e

# ses: tracking-options refusals wire the Smithy shape name as the error Code (TrackingOptionsAlreadyExistsException / TrackingOptionsDoesNotExistException) instead of AWS's unsuffixed TrackingOptionsAlreadyExists / TrackingOptionsDoesNotExist

> _Note: this issue was identified against the code base at commit `02fc915b5427575d53aa23db1844eac75d97641e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteConfigurationSetTrackingOptions

## Description
Cause 1 of 1: the two configuration-set tracking-options error classes are serialized onto the wire with an error Code that still carries the Smithy "Exception" suffix, so no client can match them by the code real SES sends. Failing check ids: ses.configuration-set-tracking-options-lifecycle-with-verified-domain, ses.tracking-options-delete-on-unset-set-fails, ses.update-configuration-set-tracking-options-missing-tracking-options-rejected, ses.update-configuration-set-tracking-options-unknown-configuration-set-rejected.

AWS: recorded behavior only for the wire code — the on-disk Smithy model is stale here and the recordings contradict it. Smithy (services/service-com-amazonaws-ses-simpleemailservice): CreateConfigurationSetTrackingOptions declares error TrackingOptionsAlreadyExistsException with awsQueryError code "TrackingOptionsAlreadyExistsException" (httpResponseCode 400); Update/DeleteConfigurationSetTrackingOptions declare TrackingOptionsDoesNotExistException with awsQueryError code "TrackingOptionsDoesNotExistException" (httpResponseCode 400). Real SES, as recorded by every check below, instead wires the UNSUFFIXED codes in the query-protocol ErrorResponse: HTTP 400 / Code "TrackingOptionsAlreadyExists" and HTTP 400 / Code "TrackingOptionsDoesNotExist". Note the sibling error on the same operations, ConfigurationSetDoesNotExistException, already models the unsuffixed form (awsQueryError code "ConfigurationSetDoesNotExist") and is served correctly by the emulator — so the suffix is a per-shape model defect for exactly these two shapes, not the service's convention.

  Message text requirement (both already match and must stay): for the duplicate-create class, the fixed text is "There is already a tracking options for configuration set <" + ">", with the configuration-set name from the request's ConfigurationSetName as the only variable part, and no trailing period. For the missing-tracking-options class, the fixed text is "There are no tracking options for configuration set <" + ">", again with only ConfigurationSetName varying and no trailing period. Status is 400 in both classes.

Emulator: serves HTTP 400 with the correct message but Code "TrackingOptionsAlreadyExistsException" where AWS sends "TrackingOptionsAlreadyExists", and Code "TrackingOptionsDoesNotExistException" where AWS sends "TrackingOptionsDoesNotExist". Replay evidence is under Evidence; in each case the (Code, Message) pair differs only in the Code's "Exception" suffix.

Why: a client cannot catch these refusals. botocore materializes the modeled/served code into client.exceptions.<Code>, so `except ses.exceptions.TrackingOptionsAlreadyExists` and `except ses.exceptions.TrackingOptionsDoesNotExist` never fire, and any hand-written `if err['Code'] == 'TrackingOptionsDoesNotExist'` branch is skipped. The two conditions this guards are the normal control flow for tracking-options management: "the set already has tracking options, switch to Update" and "the set has none, switch to Create". Against the emulator both fall through to a generic error handler, so idempotent create-or-update and delete-if-present logic that works on AWS aborts here. It also makes the two tracking-options failures indistinguishable, to a code-matching client, from an unrecognized server error.

Fix: the SES query-protocol error serializer's shape-name-to-error-Code mapping (the awsQueryError code it emits for TrackingOptionsAlreadyExistsException and TrackingOptionsDoesNotExistException), not the handlers — the handlers already pick the right error class, the right status and the right message. The on-disk Smithy model's awsQueryError code for these two shapes is itself wrong, so a serializer that reads the code straight from the model needs the recorded codes overridden for these two shapes rather than the model trusted.

Traces: the four failing checks listed above; all are mismatches on the error Code only.

## Evidence
ses.tracking-options-delete-on-unset-set-fails — DeleteConfigurationSetTrackingOptions on a configuration set that has no tracking options:
  expected (Code, Message) = ('TrackingOptionsDoesNotExist', 'There are no tracking options for configuration set <sim2real-behav-cfgset-notrack-1cda1ef0be9f>')
  got      (Code, Message) = ('TrackingOptionsDoesNotExistException', 'There are no tracking options for configuration set <sim2real-behav-cfgset-notrack-1cda1ef0be9f>')
  (the configuration-set name is a per-run value; the divergence is the Code's 'Exception' suffix)

ses.update-configuration-set-tracking-options-missing-tracking-options-rejected — same operation, same class:
  expected ('TrackingOptionsDoesNotExist', 'There are no tracking options for configuration set <...>')
  got      ('TrackingOptionsDoesNotExistException', 'There are no tracking options for configuration set <...>')

ses.update-configuration-set-tracking-options-unknown-configuration-set-rejected — Delete on a real set with no tracking options (the earlier ConfigurationSetDoesNotExist assertions in this check PASS, confirming the sibling error's code is right):
  expected ('TrackingOptionsDoesNotExist', 'There are no tracking options for configuration set <...>')
  got      ('TrackingOptionsDoesNotExistException', 'There are no tracking options for configuration set <...>')

ses.configuration-set-tracking-options-lifecycle-with-verified-domain — a second CreateConfigurationSetTrackingOptions on a set that already has them:
  expected ('TrackingOptionsAlreadyExists', 'There is already a tracking options for configuration set <...>')
  got      ('TrackingOptionsAlreadyExistsException', 'There is already a tracking options for configuration set <...>')

All four responses carry HTTP 400, which is correct; only the error Code diverges.

## Steps to Reproduce
1. ses.CreateConfigurationSet(ConfigurationSet={'Name': <new-name>}).
2. ses.DeleteConfigurationSetTrackingOptions(ConfigurationSetName=<new-name>) — the set has no tracking options.
   Observe the ClientError: AWS answers 400 with Error.Code 'TrackingOptionsDoesNotExist'; the emulator answers 400 with Error.Code 'TrackingOptionsDoesNotExistException'. Equivalently, `except ses.exceptions.TrackingOptionsDoesNotExist:` catches on AWS and does not catch against the emulator.
3. ses.CreateConfigurationSetTrackingOptions(ConfigurationSetName=<new-name>, TrackingOptions={'CustomRedirectDomain': <label under a verified apex>}) — succeeds.
4. Repeat step 3 with a different CustomRedirectDomain.
   Observe: AWS answers 400 with Error.Code 'TrackingOptionsAlreadyExists'; the emulator answers 400 with Error.Code 'TrackingOptionsAlreadyExistsException'.
5. For contrast, ses.DeleteConfigurationSetTrackingOptions(ConfigurationSetName=<name-never-created>) returns Error.Code 'ConfigurationSetDoesNotExist' on both, showing the suffix is specific to the two tracking-options error shapes.
