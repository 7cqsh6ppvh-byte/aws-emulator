Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds-data.transaction-calls-with-unusable-secrets-rejected-and-the-open-transaction-survives
Issue-Shape-Id: com.amazonaws.rdsdata#RdsDataService
Issue-Key: rds-data.transaction-calls-with-unusable-secrets-rejected-and-the-open-transaction-survives|_refused#36|AssertionError|raise AssertionError(f"the call was expected to be refused but succeeded with {body!r}")
Issue-Commit: 2f6cf32ee316cd0c98a390b7a08a14b1d6610b64

# rds-data CommitTransaction skips the secretArn precondition, so a commit with an unusable secret succeeds instead of answering InvalidSecretException 400 — and the open transaction is destroyed

> _Note: this issue was identified against the code base at commit `2f6cf32ee316cd0c98a390b7a08a14b1d6610b64`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CommitTransaction

## Description
One net-new root cause in rds-data. The nearest open issue, 20261023T045849Z-rds-data-skips-resource-secret-and-transaction-preconditions.md, covers the missing secret check on ExecuteStatement (its cause 3) and the precondition ordering of Begin/Rollback/Commit for resource and transactionId faults; it does NOT cover CommitTransaction's secret leg, and the replay below shows that leg is still absent while BeginTransaction's and BatchExecuteStatement's now work. 20261107T062403Z (terminated-transaction state) and 20261128T143206Z (pg_sleep/left()/DEFERRABLE in the data plane) are unrelated.

Cause 1 of 1: CommitTransaction never resolves or inspects the Secrets Manager secret named by secretArn; it commits the transaction on the strength of the transactionId alone.
AWS: Smithy: CommitTransaction's input members resourceArn, secretArn and transactionId are all @required, and the operation models InvalidSecretException (errorKind client, httpError 400, doc "The Secrets Manager secret used with the request isn't valid.") alongside SecretsErrorException (400), HttpEndpointNotEnabledException (400) and TransactionNotFoundException (404). AWS reads the secret on every Data API call, including the transaction-control calls, and refuses before it touches the transaction: for a secret whose SecretString is valid JSON but carries no password it answers HTTP 400, error code InvalidSecretException, message "The secret retrieved is missing the username or password." (that message is entirely fixed text — it names neither the secret nor the member); for a secret whose SecretString is not JSON at all it answers HTTP 400 / InvalidSecretException / "The secret retrieved isn't valid JSON." (also wholly fixed text). The refusal is a precondition failure, so the transaction stays open and a subsequent CommitTransaction with any secret holding the cluster's real credentials still commits it. The recorded run confirms this ordering: the same two secrets are correctly refused by BeginTransaction and BatchExecuteStatement in this emulator, and AWS refuses them on CommitTransaction with the same code and messages.
Emulator: CommitTransaction with a secretArn whose secret is valid JSON holding only {"username": ...} and no password returns HTTP 200 with body {"transactionStatus": "Transaction Committed"}. No error is raised, the secret is never fetched, and the open transaction is actually committed, so the inserts made inside it become visible to other sessions and the later well-credentialled commit has nothing left to commit.
Why: two things break for a client that relies on AWS's behavior. (1) It branches on InvalidSecretException to tell the operator the secret is malformed or lacks a password; against the emulator the call reports success, so a broken secret is never surfaced in test/CI and an authentication regression passes unnoticed. (2) Worse, the emulator applies a mutation AWS refuses: AWS leaves the transaction open and un-applied after the refusal, the emulator commits and publishes its writes. Any test asserting "a refused transaction-control call does not end my transaction" — the documented contract the surrounding check exercises — inverts, and a client that retries the commit with a good secret then gets TransactionNotFound for an id the emulator has already consumed.
Fix: the per-request precondition chain of the CommitTransaction handler — resolve and validate secretArn (the same secret-resolution step BeginTransaction and BatchExecuteStatement already run) BEFORE looking up or mutating the transaction, and map an unusable secret to InvalidSecretException at HTTP 400 with AWS's fixed message text. The same leg is needed on RollbackTransaction, whose precondition chain is the sibling of this one.
Traces: rds-data.transaction-calls-with-unusable-secrets-rejected-and-the-open-transaction-survives (first refusal case of the CommitTransaction loop: cluster_arn + the password-less secret + the open transactionId).

## Evidence
Check rds-data.transaction-calls-with-unusable-secrets-rejected-and-the-open-transaction-survives, verdict mismatch.

Earlier in the same check the emulator behaves correctly, which isolates the gap to CommitTransaction:
- BeginTransaction with a not-JSON secret -> ('InvalidSecretException', 400, "The secret retrieved isn't valid JSON.")  [pass]
- BeginTransaction with a secret lacking a password -> ('InvalidSecretException', 400, 'The secret retrieved is missing the username or password.')  [pass]
- BatchExecuteStatement with the password-less secret -> ('InvalidSecretException', 400, 'The secret retrieved is missing the username or password.')  [pass]
- BeginTransaction with the good secret, then INSERT inside it, read-your-own-write inside the transaction = [7]  [pass]

Then the first CommitTransaction refusal case fails:
Expected: ClientError ('InvalidSecretException', HTTP 400, 'The secret retrieved is missing the username or password.')
Actual:   HTTP 200, body {'transactionStatus': 'Transaction Committed'}

Harness output:
  File "check_rds_data_transaction_calls_with_unusable_secrets_rejected_and_the_open_transaction_survives.py", line 227, in run
    got = _refused(lambda r=resource, s=secret, t=tid: data.commit_transaction(...))
  File "...", line 124, in _refused
    raise AssertionError(f"the call was expected to be refused but succeeded with {body!r}")
  AssertionError: the call was expected to be refused but succeeded with {'transactionStatus': 'Transaction Committed'}

Fixed text vs variable parts of the required message: 'The secret retrieved is missing the username or password.' is 100% fixed text for this error class (no request or state values are interpolated); the sibling class is the equally fixed 'The secret retrieved isn't valid JSON.'. The error code InvalidSecretException and the status 400 are modelled (Smithy: CommitTransaction errors include InvalidSecretException, errorKind client, httpError 400). The cluster/secret/transaction identifiers in the recorded run are per-run values and are not part of the requirement.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the behavioral suite (simparity-behavioral-aws-v1), check rds-data.transaction-calls-with-unusable-secrets-rejected-and-the-open-transaction-survives.
2. secretsmanager: CreateSecret 'owner' with SecretString {"username":"ledgerowner","password":<pw>} and CreateSecret 'nopw' with SecretString {"username":"ledgerowner"} (no password member).
3. rds: create a DB subnet group, an aurora-postgresql cluster (DatabaseName=ledger, EnableHttpEndpoint=true, MasterUsername=ledgerowner/MasterUserPassword=<pw>) and a db.serverless writer; wait until the writer is available and take the cluster's DBClusterArn.
4. rds-data: ExecuteStatement with the 'owner' secret to CREATE TABLE entries (id bigint PRIMARY KEY).
5. rds-data: BeginTransaction(resourceArn=<clusterArn>, secretArn=<owner>, database=ledger) -> transactionId T; ExecuteStatement(..., transactionId=T, sql='INSERT INTO entries (id) VALUES (7)').
6. rds-data: CommitTransaction(resourceArn=<clusterArn>, secretArn=<nopw>, transactionId=T).
   Expected: HTTP 400, InvalidSecretException, 'The secret retrieved is missing the username or password.', transaction T still open and id 7 still invisible to other sessions.
   Actual:   HTTP 200 {'transactionStatus': 'Transaction Committed'} — the password-less secret is accepted and T is committed.
7. Confirm the state damage: ExecuteStatement outside any transaction with the 'owner' secret, 'SELECT id FROM entries ORDER BY id'. AWS returns [] at this point (the refused commit applied nothing); the emulator returns [7].
