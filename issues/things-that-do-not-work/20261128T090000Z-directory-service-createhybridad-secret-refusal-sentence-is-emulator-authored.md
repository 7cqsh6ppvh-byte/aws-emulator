Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ds__secretsmanager.create-hybrid-ad-secret-with-wrong-key-names-rejected ds__secretsmanager.create-hybrid-ad-secret-missing-password-key-rejected ds__secretsmanager.create-hybrid-ad-reads-only-the-awscurrent-secret-version ds__secretsmanager.create-hybrid-ad-secret-pending-deletion-rejected-until-restored
Issue-Shape-Id: com.amazonaws.directoryservice#DirectoryService_20150416
Issue-Key: ds__secretsmanager.create-hybrid-ad-secret-with-wrong-key-names-rejected|run#11|AssertionError|assert (code, message) == ("ClientException", expected), (
Issue-Key: ds__secretsmanager.create-hybrid-ad-secret-missing-password-key-rejected|run#9|AssertionError|assert (code, message) == (
Issue-Key: ds__secretsmanager.create-hybrid-ad-reads-only-the-awscurrent-secret-version|run#20|AssertionError|assert (code, message) == ("ClientException", mismatch), (
Issue-Key: ds__secretsmanager.create-hybrid-ad-secret-pending-deletion-rejected-until-restored|run#13|AssertionError|assert (code, message) == (

# directory-service CreateHybridAD refuses an unusable credentials secret in the emulator's own sentence, not in the one AWS words that ClientException with

## Operation
CreateHybridAD

## Description
`CreateHybridAD` is now implemented (see
`issues/things-that-now-work/20261127T233456Z-directory-service-createhybridad-stub.md`, which
this report splits the unresolved keys of): it reads the named secret's AWSCURRENT value over
the in-process callback, requires the two entries `CreateHybridADRequest$SecretArn` documents,
resolves the named assessment and then persists the hybrid directory. What is still wrong is
the WORDING of ONE refusal class: the `ClientException` a secret that cannot authorise the
create is refused with.

Four recorded checks compare `(code, message)` of that refusal against the sentence AWS
answered, and all four still diverge on the message alone:

* `ds__secretsmanager.create-hybrid-ad-secret-with-wrong-key-names-rejected` — a secret keyed
  `username`/`password` (the pair a database secret carries).
* `ds__secretsmanager.create-hybrid-ad-secret-missing-password-key-rejected` — a secret
  carrying `customerAdAdminDomainUsername` and no `customerAdAdminDomainPassword`.
* `ds__secretsmanager.create-hybrid-ad-reads-only-the-awscurrent-secret-version` — the good
  entries staged `AWSPENDING` only, which must be refused the same way as the wrong-keyed
  current value ("expected the key mismatch").
* `ds__secretsmanager.create-hybrid-ad-secret-pending-deletion-rejected-until-restored` — a
  secret scheduled for deletion, refused until `RestoreSecret` cancels the deletion (the
  check's post-restore expectation, the assessment lookup, already passes).

Everything else those checks assert passes: the refusal CLASS (`ClientException`, HTTP 400),
the ORDER (the secret is resolved before the assessment, so a well-formed ARN whose secret is
readable reaches the assessment lookup and is refused with
`EntityDoesNotExistException: Assessment Id <id> does not exist.`), the VERSION read (only
`AWSCURRENT` authorises a create) and the state effects (a refused create persists nothing).
The fifth check of that family,
`ds__secretsmanager.create-hybrid-ad-partial-secret-arn-rejected`, passes end to end.

## Evidence
Replaying the four checks against the emulator built from this checkout, each one's first
divergence is the refusal sentence, for example:

```text
AssertionError: a secret keyed username/password gave ('ClientException', 'The secret must
contain key-value pairs with keys matching customerAdAdminDomainUsername and
customerAdAdminDomainPassword.'), expected the key mismatch
```

```text
AssertionError: a secret scheduled for deletion gave ('ClientException', 'Invalid secret ARN.')
```

The checks hold AWS's sentence as a literal they compare against and the replay reports only
what the emulator answered, so the recorded wording cannot be read off the replay output. The
sentences the emulator states today are, in
`services/service-com-amazonaws-directoryservice-directoryservice-20150416/src/state/hybrid_ad.rs`:

* `secret_entries_defect()` — the rule `SecretArn`'s own documentation states ("The secret
  must contain key-value pairs with keys matching `customerAdAdminDomainUsername` and
  `customerAdAdminDomainPassword`."), for a current value that does not carry both entries;
* `SECRET_UNUSABLE` — "Invalid secret ARN.", this service's own fixed text (the family of
  "Invalid VPC ID." / "Invalid resource ID."), for a secret whose value the owner of secrets
  withholds.

Wordings already tried against the checks and rejected by all four, so that a later fixer does
not repeat them:

1. the documented rule sentence above (for the entries case) with Secrets Manager's own
   sentence relayed verbatim for the withheld case ("Secrets Manager can't find the specified
   secret." / "You can't perform this operation on the secret because it was marked for
   deletion.");
2. "Invalid secret ARN." alone for the withheld case, and "Invalid secret ARN." followed by the
   documented rule sentence for the entries case;
3. "Invalid secret ARN: <the ARN the request sent>." for both cases;
4. the documented rule sentence followed by the documentation's own example document, plus a
   per-key variant ("The secret must contain a key-value pair with the key matching
   customerAdAdminDomainPassword", answered as `InvalidParameterException`) for a value missing
   exactly one entry.

## Steps to Reproduce
1. `secretsmanager:CreateSecret` with a `SecretString` of `{"username":"u","password":"p"}`.
2. `ds:CreateHybridAD` with that secret's full ARN and any well-formed `AssessmentId`.
3. Observe HTTP 400 `ClientException` whose `Message` is the emulator's own sentence above
   rather than AWS's; replay any of the four checks listed and observe the same.

## Fix
The `ClientException` message of the secret-refusal path in
`services/service-com-amazonaws-directoryservice-directoryservice-20150416/src/state/hybrid_ad.rs`
(`secret_entries_defect`, `SECRET_UNUSABLE`), and the rows that pin it in
`core/router/tests/all/ds_create_hybrid_ad_from_its_assessment_and_secret.rs`. The handler
itself, the refusal class, the ordering and the AWSCURRENT-only read are correct and must not
change: only the sentence does, and it has to be the one AWS words that error class with —
whether that is one sentence for every unusable secret or a separate one per cause is part of
what the recording decides.
