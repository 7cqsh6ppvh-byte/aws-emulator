Issue-Source: trace-sweep-divergence
Issue-Trace: codecommit-repository-lifecycle-and-metadata
Issue-Step: task#10
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: codecommit-repository-lifecycle-and-metadata
Issue-Shape-Id: com.amazonaws.codecommit#CodeCommit_20150413
Issue-Key: codecommit|BatchGetRepositories|2xx->2xx|$.repositories[*].cloneUrlHttp
Issue-Key: codecommit|BatchGetRepositories|2xx->2xx|$.repositories[*].cloneUrlSsh
Issue-Commit: f3684add7d6e03828fe43c1a604779fba5b6d12a

# CodeCommit repositoryMetadata clone URLs announce the emulator's loopback endpoint instead of the AWS git-codecommit clone-URL form

> _Note: this issue was identified against the code base at commit `f3684add7d6e03828fe43c1a604779fba5b6d12a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchGetRepositories

## Description
Cause 1 of 1: every `RepositoryMetadata` the emulator serializes carries `cloneUrlHttp` and `cloneUrlSsh` built from the emulator's own data listener (an `http://` loopback host:port) rather than from the AWS CodeCommit clone-URL form, so both members have the wrong scheme and the wrong host, and the SSH URL additionally loses the port the HTTP one carries.

AWS: Smithy model com.amazonaws.codecommit#CodeCommit_20150413, output shape `RepositoryMetadata` — member `cloneUrlHttp` is documented "The URL to use for cloning the repository over HTTPS" and member `cloneUrlSsh` "The URL to use for cloning the repository over SSH". The model constrains neither beyond `String`, so the exact composition is recorded behavior only: AWS composes them from a fixed template, `https://git-codecommit.<region>.amazonaws.com/v1/repos/<repositoryName>` and `ssh://git-codecommit.<region>.amazonaws.com/v1/repos/<repositoryName>`. The fixed text of each template is the scheme (`https://` / `ssh://`), the literal host prefix `git-codecommit.`, the literal host suffix `.amazonaws.com`, and the literal path prefix `/v1/repos/`; the variable parts are the region the request is signed for and the `repositoryName` taken from the emulator's state. The region `us-west-2` and the repository names in the recording are that run's values filling the template, not part of the requirement. Notably neither template carries a port at all.

Emulator: `BatchGetRepositories` returns `cloneUrlHttp` = `http://<emulator-host>:<emulator-port>/v1/repos/<repositoryName>` (recorded as `http://127.0.0.1:34543/v1/repos/...`) and `cloneUrlSsh` = `ssh://<emulator-host>/v1/repos/<repositoryName>` (recorded as `ssh://127.0.0.1/v1/repos/...`). The status is 200 in both AWS and the emulator; only these four member values diverge. So three independent things are wrong in the composition and are wrong for every repository in the response, not just one: the HTTP scheme is `http` where AWS always emits `https`; the host is the emulator's data-listener address where AWS emits the `git-codecommit.<region>.amazonaws.com` form; and the two members are built inconsistently with each other — the HTTP one appends the listener port while the SSH one silently drops it, so the SSH URL does not even name a reachable address of the emulator it was derived from.

Why: a client that reads these members and hands them to git cannot reach the repository: `git clone $(aws codecommit get-repository --query repositoryMetadata.cloneUrlHttp)` is the documented workflow and it is given a plaintext URL, and the SSH URL names a host with no port and no SSH transport behind it. Clients that parse the announced host to recover the repository's region (the `git-codecommit.<region>.amazonaws.com` label is the only place the region appears in this response) get nothing parseable, and credential tooling keyed on the `https` protocol — the `aws codecommit credential-helper`, which only answers for an `https` request — declines to supply credentials at all. Any assertion or configuration a caller derives from the clone URL is therefore wrong for every repository the emulator reports.

Fix: the seam that composes the two clone-URL members when `RepositoryMetadata` is built — the CodeCommit repository state/serializer under services/service-com-amazonaws-codecommit-codecommit-20150413/src (the metadata builder shared by BatchGetRepositories, GetRepository, CreateRepository and UpdateRepositoryName), not the individual operation handlers, since all of them emit the same wrong composition. It must emit the AWS template for both members, deriving the region from the request's signing region and the repository name from state, and must compose the SSH member the same way it composes the HTTP one rather than dropping the authority's port on one path only.

Related: open issue 20261128T063508Z-codecommit-announces-repositorymetadata-cloneurlhttp-with-the-plaintext-http.md records the `http://` scheme as a BEHAVIORAL finding against GetRepository and carries only its two behavioral check keys; it does not carry this fixture/step replay key, says nothing about `cloneUrlSsh` or the announced host, and is scoped to GetRepository rather than the shared metadata composition BatchGetRepositories also uses. Open issues 20261025T040000Z-codecommit-announced-clone-url-is-served-with-an-untrusted-certificate.md and 20261124T051640Z-codecommit-credential-helper-git-transport-the-announced-cloneurlhttp.md concern the transport behind the announced URL, not the value announced on the wire.

Traces: codecommit-repository-lifecycle-and-metadata#task#10 (BatchGetRepositories, 200 vs 200, four diverging members: $.repositories[0].cloneUrlHttp, $.repositories[0].cloneUrlSsh, $.repositories[1].cloneUrlHttp, $.repositories[1].cloneUrlSsh).

## Evidence
Step: fixture codecommit-repository-lifecycle-and-metadata, step task#10, operation BatchGetRepositories. Expected status 200, actual status 200 — the divergence is entirely in the clone-URL member values.

Expected (real AWS), stated as the template with the recording's values filling it:
- $.repositories[*].cloneUrlHttp = `https://git-codecommit.<region>.amazonaws.com/v1/repos/<repositoryName>` — recorded as `https://git-codecommit.us-west-2.amazonaws.com/v1/repos/sim2real-probe-codecommit-repo2-e8526d35` and `.../sim2real-probe-codecommit-repo-renamed-e8526d35`.
- $.repositories[*].cloneUrlSsh = `ssh://git-codecommit.<region>.amazonaws.com/v1/repos/<repositoryName>` — recorded as `ssh://git-codecommit.us-west-2.amazonaws.com/v1/repos/sim2real-probe-codecommit-repo2-e8526d35` and `.../sim2real-probe-codecommit-repo-renamed-e8526d35`.
Fixed text in both: the scheme, `git-codecommit.`, `.amazonaws.com`, `/v1/repos/`. Variable: region (from the signing region) and repositoryName (from state). No port in either.

Actual (emulator):
- $.repositories[0].cloneUrlHttp = `http://127.0.0.1:34543/v1/repos/sim2real-probe-codecommit-repo2-e8526d35`
- $.repositories[0].cloneUrlSsh = `ssh://127.0.0.1/v1/repos/sim2real-probe-codecommit-repo2-e8526d35`
- $.repositories[1].cloneUrlHttp = `http://127.0.0.1:34543/v1/repos/sim2real-probe-codecommit-repo-renamed-e8526d35`
- $.repositories[1].cloneUrlSsh = `ssh://127.0.0.1/v1/repos/sim2real-probe-codecommit-repo-renamed-e8526d35`
The loopback host and the port 34543 are this run's listener address and are not themselves the requirement; the defect is that the emulator composes the member from its listener address at all instead of the AWS template, that it uses `http` where the template fixes `https`, and that it appends the port to cloneUrlHttp while omitting it from cloneUrlSsh. The repositoryName segment is the only part the emulator gets right.

Smithy citation: RepositoryMetadata.cloneUrlHttp — "The URL to use for cloning the repository over HTTPS."; RepositoryMetadata.cloneUrlSsh — "The URL to use for cloning the repository over SSH." (com.amazonaws.codecommit#CodeCommit_20150413).

## Steps to Reproduce
1. Create two repositories, rename one of them, so the account holds two repositories with distinct names (as fixture codecommit-repository-lifecycle-and-metadata does).
2. Call `BatchGetRepositories` with both repository names.
3. Inspect `repositories[*].cloneUrlHttp`: expect `https://git-codecommit.<region>.amazonaws.com/v1/repos/<repositoryName>`; observe `http://<emulator-host>:<emulator-port>/v1/repos/<repositoryName>` — wrong scheme, wrong host, extra port.
4. Inspect `repositories[*].cloneUrlSsh`: expect `ssh://git-codecommit.<region>.amazonaws.com/v1/repos/<repositoryName>`; observe `ssh://<emulator-host>/v1/repos/<repositoryName>` — wrong host, and the port present on cloneUrlHttp is dropped here, so the two members are composed inconsistently.
5. Confirm the same composition is served by GetRepository and CreateRepository for the same repositories, showing the fault is in the shared RepositoryMetadata builder rather than in BatchGetRepositories alone.
6. Re-replay fixture codecommit-repository-lifecycle-and-metadata, step task#10, and confirm all four members match the AWS template.
