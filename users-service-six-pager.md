# Users Service: From a Verified Prototype to a Service Others Can Depend On

**Document type:** Six-page narrative memo, draft for review
**Date:** 10 December 2026 (revised the same day at 12:10 UTC, after the command-line client was finished and
the repository was published)
**Intended audience:** Engineering and product leaders deciding whether the Users Service should become a
shared dependency for other applications; the security reviewer who must approve how it handles personal
data; and the engineers who would carry out the work.
**How to read the evidence:** *Measured* means read from the repository or from the deployed AWS account
(us-west-2) on 10 December 2026. *Estimate* means calculated from measured data; the method is in
Appendix D. *Assumption* means believed but not verified; every assumption is listed in Appendix F.
Appendix A maps each figure in this memo to its source.

---

## 1. Introduction

Almost every application we might build needs the same foundation: a place to keep records about people,
and a guarantee that only signed-in callers can read or change them. On 9 December 2026 we built that
foundation as a standalone Users Service. It is a REST API with five operations (create, list, read,
update, and delete a user record that holds an ID, a name, an email address, and two timestamps). Records
live in an Amazon DynamoDB table, and Amazon Cognito sign-in protects the API. The service runs on Amazon
API Gateway and two AWS Lambda functions written in Rust, and Terraform defines all 39 of its managed
resources. Working with an AI coding assistant, the team went from project instructions to a verified,
authenticated deployment in about an hour.

The prototype works. Its only use so far is 90 test requests: 78 over 93 minutes on 9 December, and 12 on
10 December while testing a command-line client. It returned no server errors, answered warm
single-record requests in 31 to 36 milliseconds on average, and rejected every malformed or forged token it
was sent. Its 119 automated tests (40 for the service, 79 for the client) pass in seconds without calling
AWS. Its API Gateway, Lambda, DynamoDB, and Cognito charges for December so far total three hundredths of a
cent.

It is not yet something another team should depend on, and the reasons are specific. The code is now
committed and pushed to a public GitHub repository, but the only record of what is deployed is a Terraform
state file on one workstation, and nothing gates a deployment. Any signed-in caller can list every email
address in the table and delete every record, because the service checks who a caller is but not what they
may do. `GET /users` returns the whole table in one response, which we estimate will fail outright
somewhere between 35,000 and 45,000 users. There are no alarms, so an outage would go unnoticed until a
customer reported it, and point-in-time recovery is off, so a mistaken delete can't be undone. Because the
repository is public, these gaps are described where anyone can read them while the stack is live. Finally,
the command-line client for administrators is finished and verified, but it can't yet sign in through the
multi-factor step that Priority 2 adds.

Now is the right time to act, because each gap is cheapest to close before the first consumer arrives.
The table holds 21 test records and the user pool holds two test users. Changing the list response or the
authorization rules today inconveniences no one; after a consumer integrates, the same change breaks it.
The workshop account the service runs in is also temporary and will be destroyed, and the only state that
can manage the deployed stack is one lost workstation away from disappearing.

We propose five priorities, in order. First, make the service reproducible from version control. Second,
restrict access to administrators now, and choose the fuller authorization model with the first consumer.
Third, fix the list operation while its contract is still free to change. Fourth, make the service
observable and recoverable. Fifth, keep the newly finished command-line client in step with sign-in, by
adding multi-factor support in the same change as Priority 2. We estimate 13 to 18 engineer-days over six
weeks. That figure excludes the consumer-dependent authorization work. We ask leadership for the five
decisions listed at the end of Section 6.

## 2. Goals

We separate outcomes a customer would notice from the milestones that produce them. Three facts limit how
firm these targets can be. There is no customer yet, so adoption is the first goal, and every quality
target is provisional until that customer states its needs. The only traffic so far is 90 test requests,
too few to establish real baselines; we record them so that change is visible, not because they predict
production behavior. And no owner has been named, so the dates are proposals for that owner to confirm.

**Business outcomes.** Each row reads *metric today → target → date*.

| Goal | Today → Target → Date | How we will measure it | Why it matters |
|---|---|---|---|
| G1. Adoption | 0 consuming applications → 1 named application in production → 31 Mar 2027 | Distinct app clients and principals in the API access log, excluding test identities | The service creates value only when something depends on it |
| G2. Reliability | 0 server errors in 90 test requests (too small a sample to mean much) → at least 99.9% of requests without a 5XX in every 30-day window → first full window after G1, 30 Apr 2027 | API Gateway `5XXError` ÷ `Count` on the `prod` stage | A consumer's availability is capped by ours |
| G3. Latency | No meaningful p99 yet; warm single-record averages 31–36 ms; slowest request 1,347 ms → p99 at or below 300 ms for single-record operations (provisional, to be replaced by the consumer's requirement) → 30 Apr 2027 | `responseLatency` in the access log, per route, over 30 days | Callers feel tail latency, not averages |
| G4. Recoverability | A mistaken write or delete is unrecoverable → any second in the last 35 days restorable, proven by a timed drill → enabled by 18 Dec 2026, drill by 15 Jan 2027 | Restore to a new table and compare item counts and sampled records | User records can't be recreated from anywhere else |
| G5. Access control | Every signed-in caller can read and delete every record → no caller can act on a record it isn't entitled to, enforced by tests → 15 Jan 2027 | Automated tests that present a non-administrator token and expect `403` on every method | The table holds personal data (names and emails) |
| G6. Detection | Failures go undetected (no alarms) → a notification within 5 minutes of a sustained 5XX spike → 15 Jan 2027 | Inject a fault in the test stack; time from first 5XX to notification | An undetected failure becomes a customer-reported incident |

The 300 ms latency target is about eight times today's warm average, so it can absorb occasional cold
starts when traffic is steady. If the first consumer's traffic is sparse, most of its requests will start
cold and this target will be missed. Priority 4 describes how we would detect that and what fixing it
would cost.

**Implementation milestones.** These are outputs, not outcomes; they matter only because they produce the
goals above.

| Milestone | Today → Target → Date |
|---|---|
| M1. Version control and CI | 2 commits pushed to a public GitHub repository, no CI → every change committed and gated by formatting, lint, tests, and a Terraform plan → 18 Dec 2026 |
| M2. Remote state | Local state file on one workstation → remote state with locking → 18 Dec 2026 |
| M3. Test stack and scripted end-to-end checks | Ad hoc checks against `prod` that left 21 records behind → scripted checks with cleanup against a dedicated stack → 8 Jan 2027 |
| M4. Paginated list | Whole table in one response → bounded pages with a cursor → 22 Jan 2027 |
| M5. Client supports administrator MFA | Finished client that handles only the new-password challenge → `users-cli login` completes TOTP sign-in and enrollment, covered by tests → 15 Jan 2027, with Priority 2 |

Baselines still missing are the consumer's request volume, its latency and availability needs, how often
cold starts happen (they aren't logged today; see Section 4), and the loaded cost of an engineer-day.

## 3. Tenets

These tenets decide close calls during execution. Unless you know better ones, we will use these.

1. **Change the contract now, not later.** Until a consumer integrates, we make breaking changes freely to
   get the API right. After the first integration, the contract changes only through a versioned,
   announced path. Before launch, when speed conflicts with getting the contract right, the contract wins.
2. **Authenticated is not authorized.** Every method except CORS preflight requires a verified access token.
   The service decides what a caller may do from the token's claims, never from anything in the request
   body. When security and convenience conflict, we keep the check and remove the friction with tooling.
3. **The repository is the only source of truth.** If a change wasn't committed, reviewed, and applied from
   a saved Terraform plan, it didn't happen. No one changes anything by hand in the console, and nothing
   the build needs lives only in one person's shell profile.
4. **Alarm on what the customer experiences.** We judge health at API Gateway (status codes and latency)
   and from the service's structured logs. We don't alarm on Lambda's `Errors` count for the authorizer,
   because it records every correctly rejected token as an error.
5. **Configure before you code.** Where a managed feature meets the need (Cognito groups, point-in-time
   recovery, API Gateway throttling), we use it instead of writing code. Every line of custom security or
   data-handling code is ours to maintain indefinitely.
6. **Build for ten times the known load, not for imagined scale.** We size capacity, throttling, and cost
   work to ten times the first consumer's stated volume. Multi-region deployment, caching, and pre-warmed
   capacity wait for a measured need.

## 4. State of the Business

**What exists.** A request arrives at an API Gateway REST API (regional endpoint, `prod` stage). For every
method except CORS preflight, a Lambda token authorizer checks that the caller presented a Cognito access
token, not an ID token. The token must be signed with RS256 by this user pool, issued to this stack's app
client, and unexpired. The authorizer never logs a token, only the reason for a rejection, and API Gateway
caches each accepted token's result for five minutes. Accepted requests go to the users function (Rust, arm64, 128 MB,
10-second timeout). It validates input, normalizes email addresses, and reads and writes an on-demand
DynamoDB table with an index on email.

The Cognito user pool accepts only administrator-created users and requires 12-character passwords;
multi-factor authentication is off. The whole system is 621 lines of Terraform managing 39 resources. Logs
are structured JSON kept for 30 days, and X-Ray tracing is on for both functions and the API stage.
Appendix B has the diagram and inventory.

**How it is built and run.** We assume one engineer working with an AI coding assistant built and runs the
service; the repository has a single committer identity. Deployments run from that engineer's workstation
as a Terraform plan followed by an apply. Since 10 December the code is committed and pushed to a public
GitHub repository, but there is no CI and no remote state.

The account is a locked-down workshop sandbox, and its limits shaped the design. We can't create IAM
roles, so each function uses a pre-created role. The users function may call only `GetItem`, `PutItem`,
`DeleteItem`, `Scan`, and `Query` on indexes. An update is therefore a read followed by a conditional
write, and email uniqueness is a best-effort lookup rather than a transaction. The account offers no
certificates or DNS, so the API has no custom domain, and the account will be destroyed at the end of the
workshop.

**Performance.** Almost all recorded traffic took place on 9 December between 12:23 and 13:56 UTC. On
10 December, testing the command-line client added 12 requests; one returned a 4XX and none a 5XX. The
figures in this section cover 9 December only. That day API Gateway received 78 requests. Forty-six
succeeded and none returned a 5XX. The other 32 returned a 4XX by design:

- 17 for invalid tokens
- 7 for unknown routes, or for bearer tokens sent while IAM authorization was still in effect
- 4 for invalid input
- 2 for unknown users
- 2 for duplicate emails

Average latency was 69 ms. Warm single-record operations averaged 31 to 36 ms and the list operation
121 ms. The slowest request took 1,347 ms; it was most likely a cold start of both functions.

Lambda reports 11 errors for the users function, but none came from API traffic. Two were the crash
described in Section 5. The other nine were hand-built test events sent straight to the function, which
correctly refused them. The authorizer ran 42 times, accepting 18 tokens and rejecting 24; Lambda counts
each rejection as an error. On 10 December the users function ran 7 more times and the authorizer once,
with no errors. API Gateway, Lambda, DynamoDB, and Cognito charges for 1 to 10 December total
$0.0003 (Cost Explorer estimate).

**Where it is strong.** Formatting, lint with warnings treated as errors, and all 119 tests pass (40 for the
service, 79 for the client). Writes
are conditional, so a create can't overwrite an existing record and an update can't bring back a deleted
one. The authorizer accepts only RS256 and checks issuer, expiry, token type, and client explicitly, and
13 tests cover forged, expired, tampered, and wrong-type tokens. Each function runs under a pre-created
role scoped to the calls it makes, and logs never contain tokens or request bodies.

**Where it is insufficient.**

| Gap | Evidence (measured) | Consequence |
|---|---|---|
| The stack isn't manageable from the repository | The code is pushed to GitHub, but state is a local file and the account will be destroyed | Losing the workstation loses the ability to manage, update, or cleanly destroy the deployed stack |
| Deployed code may not match the repository | Today's `terraform plan` rebuilds and redeploys both functions | The running binaries predate the last edits to the shared `Cargo.toml` and `Cargo.lock`. No one has checked whether they behave differently |
| No authorization | The authorizer passes the caller's identity to the users function, which ignores it | Any signed-in caller can list all emails and delete all records |
| The list doesn't scale | `GET /users` scans the whole table and returns it in one response | Read cost grows with every user. It fails outright at Lambda's 6 MB response limit, an estimated 35,000–45,000 users |
| No recovery | Point-in-time recovery is off; there are no backups | A mistaken `DELETE`, or `terraform destroy`, loses data permanently |
| No detection | No alarms; no stage throttling | Outages and runaway clients go unnoticed |
| Shared concurrency | The account allows 1,000 concurrent executions, but other functions reserve 890 | Our two functions compete for the other 110 with every unreserved function in the account |
| Slow revocation | Tokens are verified offline; 60-minute lifetime plus a 5-minute cache | A removed user keeps access for up to about 65 minutes |
| Email uniqueness is best-effort | The check reads an eventually consistent index before writing | Two near-simultaneous creates with the same email can both succeed |
| Client can't do MFA | `users-cli login` handles only the new-password challenge and refuses any other sign-in step | Once Priority 2 requires MFA for administrators, the client can't sign them in |
| Client changes redeploy the functions | The client shares the workspace's `Cargo.lock`, which both build triggers hash | A dependency change made for the client rebuilds and redeploys two functions whose code didn't change |

**Where visibility is missing.** We don't know who the first customer is or what it needs. We can't see
cold starts: the functions log system events only at WARN, which suppresses Lambda's per-invocation report.
In 14 days only two reports were recorded, both for failed invocations.

We also can't attribute account-wide costs. The largest December items are $62 of Amazon Bedrock model
usage and $4.13 of EC2 compute. We assume these are the AI assistant and the workstation used to build the
service. If so, building it has cost roughly 200,000 times more than running it, which is why this memo
spends no effort on runtime cost.

**Context and dependencies.** The most important alternative to this service isn't a competing product;
it is Cognito itself, which already stores a name and email for every person who can sign in. Today the
service's user records and Cognito's sign-in identities are unrelated: a record doesn't need a login, and
a login doesn't need a record. Priority 2 asks leadership to resolve this.

At runtime the service depends on API Gateway, Lambda, DynamoDB, and the user pool's public key endpoint.
Each authorizer instance fetches those keys once and keeps them for its lifetime. The build depends on the
Rust toolchain, `cargo-lambda`, Zig, and an explicit CPU-target setting recorded in Terraform.

## 5. Lessons Learned

**What worked, and why.** Three choices paid off. First, we rolled out in two phases. The data path went
live behind AWS IAM authorization, and only after it was verified did we add Cognito and the token
authorizer. Each phase had one new thing to debug, and no method was ever open without authentication.
Second, every test mocks AWS. DynamoDB calls go through a mocked SDK client, and authorizer tests sign
tokens with local keys. The service's 40 tests run in well under a second and need no credentials, and the logic
they cover produced no server errors in deployed traffic. Third, the restricted role forced a careful
design. Without `UpdateItem` or transactions we used conditional writes, which close the overwrite and
resurrection races that a naive read-then-write would have left open.

**What failed, and why.**

*The first deployment crashed.* It failed on its first invocation with an illegal-instruction signal. The
workstation's shell profile sets a Rust compiler flag that targets its own Graviton4 processor. Binaries
built that way use instructions Lambda's arm64 hardware doesn't have, yet every local test passed, because
the tests ran on the workstation. The root cause was an undeclared build input, and the fix was to declare
it: Terraform now sets the CPU target explicitly and includes it in the build trigger. The general lesson
is that unit tests can't catch a mismatch between the build and run environments, so every deployment
needs a smoke test through the real API.

*Verification was ad hoc.* The end-to-end checks were run by hand against the production stage. Project
notes record 13 of 13 checks passing and the test data cleaned up. On 10 December, though, the table still
held 21 test records and the user pool one test user. The nine hand-built test events sent straight to the
users function now sit in the same Lambda error metric a real outage would use. Because we tested in
production without a script or cleanup, our only metrics are unreliable.

*Unfinished work leaked into what we deploy.* The CLI crate went into the shared Cargo workspace with 1,635
lines of modules that were never compiled, adding 11 warnings. Each function's build trigger hashes the
shared `Cargo.toml` and `Cargo.lock`. That is why the plan rebuilds and redeploys two functions whose own
code hasn't changed. Someone also added a `[build] jobs = 2` setting to the workspace manifest, but Cargo
ignores it there as an unused key. With no commits there could be no branches, so work in progress had
nowhere else to go. On 10 December the client was finished, tested, and committed, and the `jobs` setting
was removed: on this two-CPU workstation it matched Cargo's default anyway. The coupling through the lock
file remains.

**Assumptions that proved wrong.** We assumed Lambda's error count measures failures. For a token
authorizer, 24 of 42 invocations (57%) were "errors" that were correct rejections. We assumed logging
system events at WARN only reduced noise, but it also removed our only view of cold-start time and memory
use. And we assumed a clean plan after an apply meant the build triggers were precise, when in fact they
are deliberately coarse and rebuild both functions after any change to the shared lock file.

**What changes in the next cycle.** We commit before deploying and keep unfinished work on branches. We run
end-to-end checks from a script, against a separate test stack, with cleanup, and smoke-test every
deployment through the API. And we alarm on API Gateway metrics and log-derived signals, not on raw Lambda
errors.

## 6. Strategic Priorities

We have five priorities. They are ordered by how much risk each poses to customers and by how much more
each costs if delayed. Effort figures are estimates for one engineer working the way the prototype was
built, including review and verification. The prototype's speed (about an hour) is no guide here: hardening
is dominated by decisions, review, and testing, not by writing code.

### Priority 1: Make the service durable and reproducible (week 1)

**Objective, problem, and why it matters.** Someone other than its author must be able to rebuild the
service in a different account from the repository alone. The code is now in a public GitHub repository,
but the state that records what is deployed is a local file on one workstation, in an account scheduled for
destruction, and nothing gates a deployment. Every other priority depends on this one, because without CI
none of their changes can be gated.

**Approach.**

1. *Done on 10 December:* the repository, with `Cargo.lock`, is committed and pushed to a public GitHub
   repository. The existing `.gitignore` excludes state files and build output. Because the repository is
   public, every push is published: check each change for secrets, state or plan files, tokens, real stack
   IDs, and personal email addresses before pushing. The two pushes so far were checked and contain none.
2. Move Terraform state to an S3 backend with native locking.
3. Add a CI pipeline that runs formatting, lint, tests, and `terraform plan` on every change. It builds the
   Lambda binaries on a clean runner with the CPU target set explicitly.

In this account the pipeline must run on CodeBuild with the pre-created `workshop-codebuild-role`.
Federated CI, such as GitHub Actions with OIDC, needs an IAM role we can't create here. In the long-term
account either option works.

**Alternatives and trade-offs.** The cheapest option is to stop after the push and keep deploying from the
workstation. That already removed the risk of losing the code, but deployments stay ungated and the state
stays on one machine, so it is a first step, not the end state. Terraform Cloud could manage
state too, but it adds a vendor and an account with no benefit at this size.

Release builds of two Rust functions take minutes on a cold cache, so CI needs build caching or deploys
will feel slow. Some secret scanners, including GitHub's on a public repository, will flag the two test-only RSA keys under
`tests/fixtures`. They grant no access, so we will allow-list them with an explanation rather than move them.

| Resources | Dependencies | Milestones | Success metrics | Risks and mitigation | Owner |
|---|---|---|---|---|---|
| 3–4 engineer-days; one S3 bucket; one CodeBuild project | The choice of long-term account (Decision 5); the Git remote is in place | Done 10 Dec: commit and push. Day 3: remote state and CI tests. Day 5: deploy only from CI plans | 100% of deployed changes pass CI; a plan after each CI apply shows no changes; the stack rebuilds from the repository in a clean account (time it; no baseline exists) | A state-migration error orphans resources. Back up the state file first and confirm an empty plan afterward | Not yet named (Decision 1) |

### Priority 2: Close the authorization gap before the first consumer (weeks 1–5)

**Objective, problem, and why it matters.** No caller can do anything it isn't entitled to, and user
records have a defined relationship to sign-in identities. Today authentication is the only control. Anyone
holding a valid token can list every name and email in the table and delete every record. A person removed
from Cognito keeps that power for up to about 65 minutes.

This is the largest customer-facing risk in the service, because the table holds personal data. It also
defines the API's semantics, so tenet 1 requires settling it before anyone integrates.

**Options.** There are three, and choosing among them is a product decision, not an engineering one.

- **Option A: administrator-only access.** Administrators go in a Cognito group. The authorizer allows only
  tokens that carry that group and returns an explicit deny for everyone else, which API Gateway turns into
  a `403`. This matches how the service is run today, where only an administrator creates users. It needs
  no data-model change and takes about two days, but it doesn't let people manage their own record.
- **Option B: administrators plus self-service.** Each record gains an owner, the caller's Cognito subject
  ID, with an index on it. Non-administrators can read and update only their own record. This adds a data
  migration (trivial at 21 records), a new index, and authorization logic in the users function. We
  estimate 4 to 6 days on top of Option A.
- **Option C: Cognito as the system of record.** The API becomes a thin layer over Cognito's administrative
  operations, which removes the duplicated name and email. But every read would then depend on Cognito's
  administrative request quotas, which are sized for administration, not application traffic (current
  limits still to be verified). It would also need a different execution role and a rewrite of most of the
  users function. We don't recommend it unless the consumer needs sign-in and profile data in one place.

**Recommendation.** Implement Option A now. It closes the exposure within two weeks, and Option B needs it
anyway. Decide between B and C with the first consumer by 31 January 2027. Along with Option A, make three
changes:

1. **Require TOTP multi-factor authentication for administrators.** The group is small and has full access.
   The command-line client must learn the MFA step in the same change (Priority 5).
2. **Shorten access tokens from 60 to 15 minutes.** This cuts the worst-case revocation window from about
   65 minutes to about 20, at the cost of more frequent refreshes. The client refreshes its token
   automatically, so the cost falls on scripts that use raw tokens.
3. **Make the authorizer re-fetch the pool's keys when it sees an unknown key ID.** Today it caches them
   for the life of each instance, so a key rotation would reject every valid token until the instances
   recycle.

**Alternative considered.** Replacing our authorizer with API Gateway's built-in Cognito authorizer would
remove 370 lines of security-critical code. We keep ours for now, for three reasons: the project
specification requires it, it pins tokens to our app client explicitly, and it logs why each token was
rejected. We will revisit this if the authorizer becomes a maintenance burden.

| Resources | Dependencies | Milestones | Success metrics | Risks and mitigation | Owner |
|---|---|---|---|---|---|
| 4–5 engineer-days for Option A, MFA, shorter tokens, and key refresh | Decision 3; CI from Priority 1 to gate the change | 18 Dec: model decided. 15 Jan: Option A, MFA (with client support, M5), and 15-minute tokens live with tests. 31 Jan: B-or-C decision with the consumer | No non-administrator token accepted on any method, in automated tests (G5); worst-case revocation window ≤ 20 minutes | Every administrator gets locked out. Document a break-glass procedure that uses Cognito's admin operations from the operator's AWS role | Not yet named; the security reviewer approves |

### Priority 3: Fix the list contract while it is still free (weeks 3–6)

**Objective and problem.** `GET /users` should cost the same and respond in the same time whether the
table holds 20 users or 200,000. Today the operation scans the whole table, sorts it in memory by creation
time, and returns it in one response, so every call reads every record. At today's average record size the
response would pass Lambda's 6 MB limit somewhere between 35,000 and 45,000 users, and the call would
then fail for everyone.

**Approach.** Return bounded pages. `GET /users?limit=50&cursor=…` responds with
`{"users": [...], "nextCursor": "..."}`, where the cursor is an opaque, validated encoding of DynamoDB's
continuation key. Add `GET /users?email=…` for the most common lookup, served by the existing email index.
Changing the response from a bare array to an object is a breaking change. We make it now under tenet 1,
because no external consumer exists yet. The one client that does exist is our own command-line client:
its `list` command expects the bare array and filters by name or email after fetching everything. It lives
in the same repository, so it changes in the same commit. It will follow `nextCursor` until the list is
complete, and use `?email=` for exact email lookups.

**Alternatives and trade-offs.** Scan-based pages give up today's creation-time ordering, because scan
order is arbitrary. If the consumer needs ordered lists, we would add an index with a constant partition
value and creation time as the sort key. That preserves order at the cost of a second index write per
change and a single-partition throughput ceiling, though the ceiling is far above any load we know of.

We rejected two cheaper options. Signaling the next page in a response header keeps the array shape, but
clients that ignore the header would silently receive incomplete lists. A hard cap on list size only moves
the failure point.

| Resources | Dependencies | Milestones | Success metrics | Risks and mitigation | Owner |
|---|---|---|---|---|---|
| 2–3 engineer-days, including the client's `list` command | None technical; it must land before G1's integration starts | 8 Jan: contract agreed. 22 Jan: deployed with tests, including a load test at 50,000 records in the test stack | Read units per list call bounded by page size, not table size; list p99 unchanged between 1,000 and 50,000 records | The ordering requirement surfaces late. Ask the consumer by 8 Jan; the sorted index is additive and can follow without another breaking change | Not yet named |

### Priority 4: Make the service observable and recoverable (weeks 1–5)

**Objective and problem.** We should hear about a failure before a customer does, and be able to undo any
mistaken write or delete from the past 35 days. Today there are no alarms, no dashboard, and no
throttling, and nothing can be recovered. Our only health signals are mixed with test traffic and, for the
authorizer, with correct rejections. We can't see cold starts.

**Approach.**

1. **Enable point-in-time recovery in week 1.** It is a one-line change. It also guards against an
   accidental `terraform destroy`, because deleting a table with recovery enabled leaves a system backup
   for 35 days. The plan already includes a rebuild of both functions, so this first apply will also
   redeploy them; we will smoke-test afterward.
2. **Add alarms that notify an SNS topic:**
   - API Gateway 5XX rate and p99 latency
   - Lambda throttles
   - log-derived metrics for DynamoDB failures in the users function, failures to fetch the pool's keys,
     and token rejections by reason
3. **Set stage throttling** at ten times the consumer's stated peak (tenet 6), so one faulty client can't
   exhaust the 110 shared concurrent executions.
4. **Stand up a separate test stack, so test traffic stops polluting production metrics.** The Terraform
   prefix variable already supports a second stack. First, the account-level API Gateway logging setting
   has to move out of the per-stack code, or both stacks would manage it.
5. **Measure cold starts with X-Ray,** which is already on, instead of changing the project's WARN logging
   convention. We will propose changing the convention only if X-Ray proves insufficient.

**Alternatives and trade-offs.** Point-in-time recovery costs in proportion to table size, which is
negligible at 3 KB and still small at the scales in Priority 3. Throttling can reject legitimate bursts,
which is why we size it from the consumer's stated volume rather than guess. If sparse traffic makes most
requests cold and G3 is missed, the remedies are provisioned concurrency, which costs money every hour, or
a relaxed target; we will choose with X-Ray data. We considered alarming on Lambda's built-in error
metrics, because they need no setup. We rejected that because, as Section 5 shows, those metrics currently
mix correct behavior with test noise.

| Resources | Dependencies | Milestones | Success metrics | Risks and mitigation | Owner |
|---|---|---|---|---|---|
| 3–4 engineer-days; an SNS topic; an on-call contact | CI from Priority 1; the consumer's peak volume for throttling; an owner to receive notifications | 18 Dec: recovery on. 8 Jan: test stack and scripted checks (M3). 15 Jan: alarms live and restore drill done (G4, G6) | Injected fault to notification ≤ 5 minutes; the restore drill recovers every record; no test requests in `prod` metrics after 8 Jan | Noisy alarms get ignored. Start with few alarms, each with a written response, and review after 30 days | Not yet named |

### Priority 5: Keep the command-line client in step with sign-in (weeks 1–5)

**Objective and problem.** Administrators should keep using the command-line client after Priority 2 turns
on MFA. Until 10 December an administrator signed in by running three AWS CLI commands, one with a JSON
payload built by `jq`, and then called the API with `curl`. The client now replaces that. `users-cli login`
signs in with an email and password, keeps the tokens in a file only its owner can read, and refreshes the
access token before it expires. `list`, `get`, `create`, `update`, and `delete` call the API, and running
the client with no command opens an interactive shell. Its 79 tests run without calling AWS. On
10 December it was verified against the deployed stack with a real Cognito user: sign-in, all five
operations, and the rejection of a duplicate email. Creating Cognito users still needs the AWS CLI.

The client handles only one sign-in challenge, the new password Cognito requires after an administrator
sets a temporary one. It refuses any other step with an explanation. Once Option A requires TOTP MFA for
administrators, the client could no longer sign them in.

**Approach.** Add the two Cognito challenges that MFA introduces, in the same change that turns MFA on:
entering a code from the authenticator app (`SOFTWARE_TOKEN_MFA`), and first-time enrollment (`MFA_SETUP`,
which links an authenticator app to the account). Test both with the mocked Cognito client the existing tests
use. We estimate 1 to 2 engineer-days (Assumption A8).

**Alternatives and trade-offs.** We considered dropping the client and keeping the AWS CLI instructions.
That saves the MFA work, but it throws away finished, tested work that removes the friction administrators
feel most. Under MFA, the AWS CLI path gets harder still: one more command for each code. We also
considered moving the client out of the shared Cargo workspace, so that its dependency changes stop
rebuilding the functions. That would break the project's convention of one workspace with one lock file.
Once Priority 1 deploys only from CI with a smoke test, the extra redeployments cost minutes and carry no
risk, so we accept them.

| Resources | Dependencies | Milestones | Success metrics | Risks and mitigation | Owner |
|---|---|---|---|---|---|
| 1–2 engineer-days | Priority 2's MFA design; CI from Priority 1 to gate the change | 15 Jan: client MFA ships with Option A (M5) | An administrator with MFA signs in through `users-cli login`, in automated tests and once against the test stack | MFA ships without client support and locks administrators out of the client (not the service, because the AWS CLI path still works). Ship both in one change, gated by a test that signs in through the MFA challenge | Not yet named |

### What we will not prioritize, and why

- **A custom domain.** The account can't issue certificates or DNS records, and the default API endpoint is
  adequate for internal consumers.
- **Multi-region deployment or global tables.** No availability requirement justifies them, and the managed
  services we use already span multiple Availability Zones.
- **Strict email uniqueness.** The safe design needs DynamoDB transactions, which our role can't call.
  A collision needs two near-simultaneous creates with the same address, which is unlikely while only
  administrators create users. We will revisit this in the long-term account, where the role can change.
- **Performance or cost tuning** (memory size, provisioned concurrency). We will wait until X-Ray and real
  traffic show a problem. Runtime cost today is a rounding error.
- **Self-service sign-up, social sign-in, or a hosted sign-in page.** No consumer has asked for them, and
  each widens who can obtain a token.
- **A web application firewall.** Every route already requires a token, and throttling will limit what a
  single client can do. We will revisit this if a consumer exposes the API to browsers on the public
  internet.

### Decisions requested and next steps

We ask leadership to make five decisions:

1. **Name an accountable owner and the first consuming application** by 17 December 2026. Every target in
   Section 2 stays provisional until then.
2. **Approve Priorities 1 to 5 and the list of non-priorities.**
3. **Approve the authorization model:** administrator-only access (Option A) now, with the choice between
   Options B and C made with the consumer by 31 January 2027.
4. **Approve keeping the command-line client** as the administrators' tool, with MFA support delivered in
   the same change as Priority 2's administrator MFA.
5. **Choose the long-term AWS account** before the workshop account is destroyed. Priority 1's remote state
   and CI should be built there.

If these are approved, the next five working days are:

- **Day 1:** Enable point-in-time recovery; the repository was already committed and pushed on
  10 December. Also decide whether to delete the 21 test records and the two test users or keep them as
  seed data for the test stack.
- **Days 2 to 4:** Move state to the remote backend and add CI.
- **Day 5 onward:** Deploy only from CI.

---

## Appendix

### A. Evidence register

| # | Claim | Type | Source |
|---|---|---|---|
| 1 | 39 managed resources (37 in AWS, 2 build steps) plus 6 data sources | Measured | `terraform state list`, 10 Dec 2026 |
| 2 | Repository has 2 commits (11:08 and 11:58 UTC on 10 Dec), pushed to a public GitHub repository | Measured | `git log`; GitHub API repository visibility, 10 Dec 2026 |
| 3 | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass; 119 tests (users 5 unit + 18 integration; authorizer 4 unit + 13 integration; CLI 79 integration) | Measured | Cargo 1.100.1, 10 Dec 2026, after commit `412bd4a` |
| 4 | Before 10 Dec: 11 unused-dependency warnings in `users-cli` and `[build]` reported as an unused manifest key. Now: 0 warnings; `[build] jobs = 2` removed (the workstation has 2 CPUs, Cargo's default job count) | Measured | Cargo runs before and after; `nproc` |
| 5 | Before 10 Dec: CLI modules not compiled (`main.rs` printed "Hello, world!"; 1,635 lines across 8 files). Now: 11 source files, 3,031 lines, plus 1,819 lines of tests; sign-in, the five operations, and the duplicate-email `409` verified against the deployed stack with a real Cognito user | Measured | Source files; client run against `prod`, 10 Dec 11:43–11:46 UTC |
| 6 | 78 API requests between 12:23:02 and 13:56:06 UTC on 9 Dec (46 2XX, 32 4XX, 0 5XX); 12 more on 10 Dec through 12:10 UTC (1 4XX, 0 5XX) | Measured | API access log (Logs Insights); CloudWatch `Count`, `4XXError`, `5XXError`, daily sums |
| 7 | Latency: average 69 ms; p99 1,288 ms; maximum 1,346 ms (CloudWatch) or 1,347 ms (access log) | Measured | CloudWatch `Latency`; access-log `responseLatency` |
| 8 | Warm averages: GET one 34 ms, PUT 36 ms, DELETE 31 ms; list 121 ms | Measured | Access log, grouped by route and status |
| 9 | Users function on 9 Dec: 101 invocations, 11 errors (2 `Runtime.ExitError` at 12:23, 9 event-deserialization failures at 13:52). On 10 Dec: 7 invocations, 0 errors | Measured | CloudWatch `Invocations`/`Errors`; function log |
| 10 | 50 of the 101 invocations did not come through the API | Inferred | 101 invocations − 51 requests that API Gateway forwarded |
| 11 | Authorizer on 9 Dec: 42 invocations; 18 accepted; 24 rejected (malformed 12, no key ID 8, bad signature 2, not an access token 1, missing claims 1). On 10 Dec: 1 invocation, 0 errors | Measured | CloudWatch; authorizer log `reason` field |
| 12 | Table holds 21 items, 3,009 bytes (count re-checked 10 Dec 12:10 UTC) | Measured | `Scan` with `Select=COUNT`; `DescribeTable` (size refreshes about every six hours) |
| 13 | User pool has 2 users (one created 9 Dec; one created 10 Dec to test the client); MFA off; Essentials tier | Measured | `ListUsers`, `DescribeUserPool`, 10 Dec 12:10 UTC |
| 14 | Point-in-time recovery disabled (re-checked 10 Dec 12:10 UTC); deletion protection off; encryption with the AWS managed KMS key | Measured | `DescribeContinuousBackups`, `DescribeTable` |
| 15 | No CloudWatch alarms with the `workshop` prefix; no stage method settings (no throttling override) | Measured | `DescribeAlarms`, `GetStage` |
| 16 | Account Lambda concurrency 1,000, unreserved 110; API Gateway account throttle 10,000 rps, burst 5,000 | Measured | Lambda `GetAccountSettings`; API Gateway `GetAccount` |
| 17 | December 1–10 charges: API Gateway $0.000189, Lambda $0.000064, DynamoDB $0.000055, Cognito $0 (total ≈ $0.0003) | Measured (estimated by AWS) | Cost Explorer, unblended, by service, account-level |
| 18 | December 1–10 charges: Amazon Bedrock ≈ $62.01 ($59.35 Claude Opus 5.5); EC2 compute $4.13; CloudWatch $0.30 (account-wide) | Measured; attribution is Assumption A3 | Cost Explorer |
| 19 | Today's plan: 2 to add, 2 to change, 2 to destroy (both build steps replaced, both functions updated) | Measured | `terraform plan`, 10 Dec 2026; same result after commit `412bd4a` |
| 20 | Worst-case revocation window of about 65 minutes | Derived | `access_token_validity = 60` minutes; `authorizer_result_ttl_in_seconds = 300` |
| 21 | Lambda buffered response limit is 6 MB | AWS documentation | Lambda invoke-mode documentation |
| 22 | Deleting a table with point-in-time recovery enabled creates a system backup retained 35 days | AWS documentation | DynamoDB `BackupType` reference |
| 23 | List failure point of 35,000–45,000 users | Estimate | Appendix D |
| 24 | The users role allows only GetItem, PutItem, DeleteItem, Scan, and Query on indexes | Project documentation | `CLAUDE.md`; not independently verified via IAM |
| 25 | 13 of 13 end-to-end checks passed and test data was cleaned up (9 Dec) | Project notes | Contradicted on cleanup by rows 12 and 13 |
| 26 | Only 2 Lambda platform reports in 14 days, both for failed invocations | Measured | Logs Insights on the users function log |
| 27 | First deployment crashed with an illegal-instruction signal caused by a Graviton4 compiler target | Measured (crash) and project notes (diagnosis) | Function log at 12:23; project notes; fix visible in `infrastructure/variables.tf` |
| 28 | AWS pricing API not available to this role, so Appendix D gives units rather than prices | Measured | `pricing:GetProducts` returned `AccessDeniedException` |

### B. Architecture and inventory

```
 Client (users-cli, script, future application)
   │  HTTPS with  Authorization: Bearer <Cognito access token>
   ▼
 API Gateway REST API "workshop-users-api", stage "prod"
   (regional endpoint, X-Ray on, JSON access logs kept 30 days, CORS on every response)
   │
   ├─ 1. TOKEN authorizer, result cached 300 s per token
   │      └─► Lambda "workshop-authorizer" (Rust, arm64, 128 MB, 10 s)
   │            fetches the user pool's public keys once per instance and caches them
   │
   └─ 2. Lambda proxy integration
          └─► Lambda "workshop-users" (Rust, arm64, 128 MB, 10 s)
                GetItem · conditional PutItem · DeleteItem · Scan · Query on email-index
                └─► DynamoDB "workshop-users" (on-demand; key userid; index email-index, keys only)

 Cognito user pool "workshop-users-pool": admin-created users only, 12-character passwords, MFA off
   └─ app client "workshop-users-cli-client": public; password, SRP, and refresh-token sign-in;
      60-minute access tokens, 30-day refresh tokens, token revocation on
```

| Component | Terraform file | Notable configuration |
|---|---|---|
| REST API, 2 resources, 5 proxy methods, 2 CORS preflight methods, 2 gateway responses, authorizer, deployment, stage, access log group, account logging setting | `api_gateway.tf` (255 lines) | All non-OPTIONS methods use `CUSTOM` authorization; deployment triggers built from IDs only |
| Users function, log group, build step, invoke permission | `lambda_users.tf` (93) | `USERS_TABLE_NAME` environment variable; JSON logs (application INFO, system WARN) |
| Authorizer function, log group, build step, invoke permission | `lambda_authorizer.tf` (94) | Issuer and client ID passed as environment variables |
| Table | `dynamodb.tf` (36) | On-demand; AWS managed KMS key; no point-in-time recovery |
| User pool and app client | `cognito.tf` (64) | Admin-create-only; token lifetimes as above |
| Provider, variables, outputs | `providers.tf`, `variables.tf`, `outputs.tf` (79) | Region from `AWS_REGION`; default tags; Lambda CPU target `neoverse-n1` |

Code size: users function 577 lines; authorizer 370 lines; their tests 779 lines; command-line client
3,031 lines plus 1,819 lines of tests.
Deployed package sizes: users 4.4 MB, authorizer 2.5 MB.

### C. Measured traffic and build history

**Requests by route and outcome (API access log, 9 Dec 2026)**

| Route | Status | Count | Avg ms | Max ms | Notes |
|---|---|---|---|---|---|
| POST /users | 201 | 24 | 96 | 1,347 | Includes the coldest request |
| GET /users | 401 | 17 | 90 | 678 | Invalid tokens, by design |
| GET /users | 200 | 8 | 121 | 679 | Full-table list |
| GET /users/{userid} | 200 | 4 | 34 | 37 | |
| PUT /users/{userid} | 200 | 4 | 36 | 40 | |
| DELETE /users/{userid} | 204 | 3 | 31 | 35 | |
| OPTIONS (both resources) | 200 | 3 | 3 | 4 | CORS preflight, no Lambda |
| various | 403 | 7 | — | — | 4 unknown routes or methods; 3 bearer tokens sent to IAM-authorized methods |
| GET /users/{userid}, POST /users | 400 | 4 | 31 | 36 | Invalid ID or body |
| POST /users | 409 | 2 | 40 | 42 | Duplicate email |
| GET /users/{userid} | 404 | 2 | 33 | 34 | Unknown user |

**Build history, reconstructed** from file modification times (which show the last edit, not creation),
resource creation times, and logs. All times are UTC on 9 December unless noted.

| Time | Event |
|---|---|
| 12:02 | Project instructions last edited |
| 12:11–12:18 | Users function written |
| 12:22 | Table and API stage created (phase 1, IAM authorization) |
| 12:23 | First invocations crash: illegal instruction |
| 12:39–12:40 | User pool created; stage switched to the token authorizer (phase 2) |
| 12:40–13:00 | Authenticated end-to-end checks |
| 13:51 | Both functions redeployed |
| 13:52 | 9 hand-built test events refused by the users function |
| 13:50–13:56 | 10 more records created through the API; last recorded request at 13:56 |
| 14:11–14:19 | CLI crate added to the workspace; modules written but never connected |
| 02:56 on 10 Dec | Workspace `Cargo.toml` edited (adds the ignored `[build] jobs = 2`) |
| 11:08 on 10 Dec | Initial commit |
| Before 11:43 on 10 Dec | Client connected and tested (79 tests); `[build] jobs = 2` removed |
| 11:43–11:46 on 10 Dec | Client verified against `prod` with a new Cognito test user (12 API requests) |
| 11:58 on 10 Dec | Second commit; both commits pushed to a public GitHub repository |

### D. Cost model and estimates

**Units consumed per request.** Assumes items under 1 KB. Every request also incurs one API Gateway REST
request and one users-function invocation (average 46 ms at 128 MB, measured). The authorizer runs at most
once per token every five minutes.

| Operation | DynamoDB reads | DynamoDB writes |
|---|---|---|
| GET /users/{userid} | 1 strongly consistent read = 1 read unit | 0 |
| POST /users | 1 index query (eventually consistent) = 0.5 read units | 1 item + 1 index entry = 2 write units |
| PUT /users/{userid}, name only | 1 read unit | 1 write unit (index unchanged, keys-only projection) |
| PUT /users/{userid}, new email | 1.5 read units | 1 item + 2 index changes = 3 write units |
| DELETE /users/{userid} | 0 | 1 item + 1 index entry = 2 write units |
| GET /users (today) | 0.5 read units per 4 KB of table, every call | 0 |

At the estimated failure point of about 40,000 users (around 5.7 MB of table), each list call would consume
roughly 700 read units. After Priority 3, a 50-item page consumes about 1 read unit.

Prices aren't included because this account's role can't call the AWS pricing API. Apply current public
us-west-2 prices to these units. The measured actuals for 1–10 December (Appendix A, rows 17 and 18) show
runtime cost is negligible at current volume.

**List failure point.** The table's measured average stored item size is 143 bytes (3,009 bytes ÷ 21
items). The sample record in the README serializes to about 168 bytes of JSON, including the separating
comma. Lambda's 6 MB buffered response limit therefore holds roughly 37,000 users at 168
bytes each and 44,000 at 143 bytes. Real names and emails that are longer than the test data would lower
this. The other limits (10-second function timeout, 29-second API Gateway integration timeout, 128 MB
memory) are not binding at that size.

**Throughput ceiling.** With 110 unreserved concurrent executions shared across the account and an average
duration of 46 ms, the users function could serve roughly 2,000 requests per second before Lambda throttles
(110 ÷ 0.046 s ≈ 2,400, rounded down for the authorizer and other unreserved functions). That is far above
any known need. The risk is that another function in the account consumes the shared pool.

### E. Risk matrix

| Risk | Likelihood | Impact | Mitigation | Priority |
|---|---|---|---|---|
| Workstation loss destroys the ability to manage the stack (the code is safe in GitHub) | Medium (temporary account) | High | Remote state (commit and push done) | P1 |
| The public repository describes open gaps of a live stack | Certain (the repository is public by decision) | Medium | Close the authorization gap and enable recovery first; keep secrets and real IDs out of every push | P1, P2, P4 |
| A token holder reads every email or deletes every record | Medium | High | Option A, MFA for administrators | P2 |
| Mistaken delete or `terraform destroy` loses data | Medium | High | Point-in-time recovery | P4 |
| Outage goes undetected | Medium | High | Alarms, test stack | P4 |
| List fails at scale | Low now; certain at about 35,000–45,000 users | High | Pagination | P3 |
| A signing-key rotation rejects every valid token until instances recycle | Low | High | Re-fetch keys on an unknown key ID | P2 |
| Deployed binaries differ from the repository | Unknown | Medium | Redeploy from CI with a smoke test | P1 |
| Other functions starve the shared concurrency pool | Low to medium | Medium | Stage throttling; reserved concurrency only if measured need | P4 |
| Sparse traffic leaves most requests cold and G3 is missed | Medium | Medium | Measure with X-Ray; decide on provisioned concurrency with data | P4 |
| Administrator MFA ships without client support and locks administrators out of the client | Medium if shipped separately | Low (the AWS CLI path still works) | One change with a test that signs in through the MFA challenge | P5 |
| Duplicate emails through a race | Low | Low | Accept; use transactions in the long-term account | Not prioritized |

### F. Assumptions and unresolved questions

**Assumptions**

- A1. The service will be used by internal applications and administrators, not directly by the public.
- A2. One engineer, working with an AI coding assistant, built and operates the service (single committer
  identity; session notes).
- A3. Most of the December Bedrock and EC2 charges come from building the service (the AI assistant and the
  workstation). Cost Explorer can't confirm this.
- A4. All 90 recorded requests were test traffic: 78 from the build session and 12 from testing the client.
- A5. The 21 records and the Cognito user created on 9 December are test data. Their purpose isn't
  documented. The second user was created on 10 December to test the client.
- A6. Effort estimates assume one engineer working as the prototype was built, including review and
  verification.
- A7. The schedule assumes reduced capacity between 21 December 2026 and 1 January 2027.
- A8. Client MFA support takes 1 to 2 engineer-days. That assumes Cognito's two TOTP challenges
  (`SOFTWARE_TOKEN_MFA` and `MFA_SETUP`) only. The client already separates challenge handling, and its
  tests already mock Cognito.

**Unresolved questions**

- Q1. Who is the first consumer, and what volume, latency, and availability does it need?
- Q2. Should a user record correspond to a person who can sign in (Options B and C), or are records
  independent data that administrators manage (Option A alone)?
- Q3. When will the workshop account be destroyed, and where will the service live afterward?
- Q4. What retention and privacy obligations apply to names, emails, and the source IP addresses kept in
  access logs for 30 days?
- Q5. Do the deployed binaries behave differently from what the repository would build today?
- Q6. *Resolved 10 December:* `[build] jobs = 2` had no effect in either place, because the workstation has
  two CPUs and Cargo already defaults to one job per CPU. It was removed.
- Q7. Does the consumer need lists ordered by creation time?

### G. Implementation timeline

| Week of | Work | Exit criteria |
|---|---|---|
| 14 Dec 2026 | P1 remote state and CI (commit and push done 10 Dec); P4 point-in-time recovery; Decisions 1–5 | M1, M2; G4 enabled |
| 21 Dec and 28 Dec | Reduced capacity (A7): P2 Option A design; consumer conversations for Q1, Q2, Q7 | Option A design reviewed |
| 4 Jan 2027 | P4 test stack and scripted end-to-end checks; P3 contract agreed | M3 (8 Jan) |
| 11 Jan | P2 Option A, MFA, 15-minute tokens, key refresh; P5 client MFA in the same change; P4 alarms and restore drill | G4 drill, G5, G6, M5 (15 Jan) |
| 18 Jan | P3 pagination and load test | M4 (22 Jan) |
| 25 Jan | Option B or C decision with the consumer | Decision recorded (31 Jan) |
| Feb–Mar | Consumer integration | G1 (31 Mar) |
| Apr | First 30-day measurement window | G2, G3 (30 Apr) |
