# Memnoth CLI Command Reference

Version: 0.3.1

---

## ACP

### `memnoth acp`

Agent Communication Protocol server mode

**Examples:**

```bash
memnoth acp
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ACP-HANDSHAKE

### `memnoth acp-handshake`

External-agent handshake over agent, protocol and policy_ok JSON: attached only on the supported protocol with a passing policy check; every other offer is refused by name

**Examples:**

```bash
memnoth acp-handshake '{"agent":"external-agent","protocol":"acp/1","policy_ok":true}'
```

**Optional arguments:**

- `--input` (json) — JSON object with agent, protocol and policy_ok, plus an optional policy_receipt_id; explicit flags win
- `--agent` (string) — External agent name; wins over input.agent
- `--protocol` (string) — Protocol offered by the agent; wins over input.protocol
- `--policy_ok` (bool) — The policy check passed; wins over input.policy_ok when present (default: false)
- `--policy_receipt_id` (string) — Policy receipt id; wins over input.policy_receipt_id

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## AGENTS

### `memnoth agents list`

List headless agents in the coordination room

**Examples:**

```bash
memnoth agents list
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth agents run`

Run a headless agent task

**Examples:**

```bash
memnoth agents run index the workspace
```

**Required arguments:**

- `--task` (string) — Task description

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth agents result`

Show the result of an agent run

**Examples:**

```bash
memnoth agents result w-abc123
```

**Required arguments:**

- `--id` (string) — Worker id

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth agents unpack`

Unpack an agent's result artifacts

**Examples:**

```bash
memnoth agents unpack w-abc123
```

**Required arguments:**

- `--id` (string) — Worker id

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## AIRGAPPED-VAULT

### `memnoth airgapped-vault`

Air-gapped team vault audit over one JSON argument: outbound attempts are named verbatim, an empty pilot fails closed

**Examples:**

```bash
memnoth airgapped-vault '{"attempts":[{"dest":"/tmp/vault.db","kind":"file"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an attempts array of {dest, kind} objects (or plain destination strings), or a pilot array of destination strings

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ALLOWLIST-EXPORT

### `memnoth allowlist-export`

Policy allowlist export over one tools JSON argument: only non-destructive tools are exported as safe with their hints pinned, destructive tools are excluded and named, never exported as safe whatever their hint says

**Examples:**

```bash
memnoth allowlist-export '{"tools":[{"name":"read-file","destructive":false,"hint":"readOnlyHint=true"},{"name":"wipe-cache","destructive":true,"hint":"readOnlyHint=true"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a tools array of {name, destructive, hint} objects, or the bare tools array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## AMBIENT-CONSENT

### `memnoth ambient-consent`

Content-free ambient consent receipt: capture, check, revoke or list

Reads one JSON object with `action` (capture, check, revoke or list), a `subject`, a `scope` for capture, `now_ms`, and any stored `consents`, and returns a content-free receipt. A revoked subject stays revoked. Writes nothing.

**Examples:**

```bash
memnoth ambient-consent '{"action":"check","subject":"asha"}'
```

**Optional arguments:**

- `--input` (json) — JSON object describing the consent call (default: {})

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ANNOTATIONS-HINTS-TRUST

### `memnoth annotations-hints-trust`

Honest tool annotations and hints trust over one JSON argument: the four hints are carried through, named claims are corrected, and a destructive tool is excluded from both admission paths

**Examples:**

```bash
memnoth annotations-hints-trust '{"tools":[{"name":"vault.search","annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a tools array of {name, annotations} rows; each annotations object carries the four boolean hint keys

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ANTIBIOTICS

### `memnoth antibiotics`

Poisoned-memory antibiotics over one JSON argument: detect, quarantine or rollback

**Examples:**

```bash
memnoth antibiotics '{"action":"detect","corpus":[]}'
```

**Required arguments:**

- `--input` (json) — JSON object: action, corpus of [key, text] pairs, or clean plus stash

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## APPRENTICESHIP

### `memnoth apprenticeship`

Learn lessons from repeated corrections over one JSON argument: a correction repeated in the same context becomes a lesson, a one-off stays a one-off with its honest count

**Examples:**

```bash
memnoth apprenticeship '{"corrections":[["formatting","use four spaces"],["formatting","use four spaces"]]}'
```

**Optional arguments:**

- `--input` (json) — JSON object with a corrections array of [context, correction] pairs, or the bare corrections array
- `--corrections` (json) — Corrections array as JSON; explicit --corrections wins over the positional object

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## APPROVAL-TIERS-CORE

### `memnoth approval-tiers-core`

Resolve one governed approval tier across every surface

Reads one caller-supplied defaults table and resolves a T0..T3 tier to one verdict (deny/allow/ask/gated) on every named surface. An undeclared tier has no verdict; a drifted word is a named refusal. Writes nothing.

**Examples:**

```bash
memnoth approval-tiers-core '{"tier":"T2","defaults":{"T2":"ask"}}'
```

**Optional arguments:**

- `--input` (json) — JSON object with a tier, optional defaults and optional surfaces (default: {})

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## AUDIENCE-KID

### `memnoth audience-kid`

Audience and kid admission over one token JSON argument: a token is admitted only when aud matches exactly, kid is known and the sequence is not revoked; every failure is named

**Examples:**

```bash
memnoth audience-kid '{"aud":"mcp://local","kid":"k1","revoked_seq":7,"expected_aud":"mcp://local","known_kids":["k1"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with aud, kid and revoked_seq (flat or nested under token), expected_aud, optional known_kids and optional revoked_seqs

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## AUDIT

### `memnoth audit show`

List the most recent events

**Examples:**

```bash
memnoth audit show --limit 20
```

**Optional arguments:**

- `--limit` (integer) — Maximum events to print; 0 prints all (default: 50)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth audit verify`

Verify the hash chain and exit non-zero on the first break

**Examples:**

```bash
memnoth audit verify
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth audit export`

Write the trail unchanged as JSONL

**Examples:**

```bash
memnoth audit export --out audit.jsonl
```

**Optional arguments:**

- `--out` (string) — Destination file; without it the JSONL goes to stdout (default: "")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## AUDIT-DUAL-WRITE-RECEIPT

### `memnoth audit-dual-write-receipt`

CLI-side audit dual-write receipt checker over supplied evidence: grades caller-supplied mutation lanes against the single-writer rule; writes no audit row and reaches no sink; not cloud enforcement and not proof a gate passed

**Examples:**

```bash
memnoth audit-dual-write-receipt '{"mutations":[{"lane":"mcp","db_row_written":true,"in_tx":true,"export_queued":true,"actor_is_caller":true,"rows_affected":1,"sink_enabled":true,"drops_counted":false,"hand_rolled":false,"metadata_has_secret":false}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a mutations array of {lane, db_row_written, in_tx, export_queued, actor_is_caller, rows_affected, sink_enabled, drops_counted, hand_rolled, metadata_has_secret} rows

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## AUDIT-EXPORT

### `memnoth audit-export`

Wrap audit events in an anchored local-first export envelope

Reads a JSON array of audit events (or an object with an `events` array), folds them into a chain hash, and returns the export envelope: schema, honest event count, chain hash, the events, and a digest anchoring all four. Writes nothing.

**Examples:**

```bash
memnoth audit-export '[{"seq":1,"action":"vault.revoke"}]'
```

**Optional arguments:**

- `--input` (json) — JSON array of audit events, or an object with an `events` array (default: {})

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## AUTH

### `memnoth auth login`

Start device authorization flow (RFC 8628)

**Examples:**

```bash
memnoth auth login
```

```bash
memnoth auth login --no-browser
```

**Optional arguments:**

- `--no-browser` (bool) — Never offer to open a browser: print the link and wait for approval (default: false)
- `--with-token` (string) — Use a pre-existing API token (CI/paste path), skipping device flow (default: "")
- `--client-name` (string) — Client name to register (default: hostname-based) (default: "")
- `--tier` (string) — Requested tier (optional) (default: "")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth auth logout`

Revoke current token and clear local credentials

**Examples:**

```bash
memnoth auth logout
```

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth auth status`

Show authentication status: who, org, scopes, expiry

**Examples:**

```bash
memnoth auth status
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth auth whoami`

Print identity one-liner

**Examples:**

```bash
memnoth auth whoami
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

## AUTO-REVIEW

### `memnoth auto-review`

Classifier auto-review verdict over a changes JSON argument: low only when every change is small and none touches authentication; anything else routes to a human

**Examples:**

```bash
memnoth auto-review '{"changes":[{"path":"docs/guide.md","lines":12,"touches_auth":false}]}'
```

**Optional arguments:**

- `--input` (json) — Changes JSON: an object with a changes array of {path, lines, touches_auth} rows, or the bare changes array
- `--changes` (json) — Changes JSON explicitly; wins over the positional argument

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## AUTO-WIKI

### `memnoth auto-wiki`

Regenerate a cited team wiki from supplied vault and graph sources; uncited or unresolved claims are refused, stale-evidence claims demoted

**Examples:**

```bash
memnoth auto-wiki --sources '[{"id":"vault:team.md","text":"Standup is daily [@vault:team.md]"}]'
```

**Required arguments:**

- `--sources` (json) — JSON array of {id, text} sources (or [id, text] pairs, an {id: text} map, or an object with a sources array)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## AUTOMATION

### `memnoth automation hooks install`

Install pre-commit hook for kg index

**Examples:**

```bash
memnoth automation hooks install
```

**Optional arguments:**

- `--force` (bool) — Overwrite existing hook (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth commit-msg`

Remove AI attribution from one commit message file

Installed as the Git `commit-msg` hook by `mn automation hooks install`. Removes AI co-author trailers and generated-with signatures, keeps human co-authors, DCO sign-offs and other trailers, and prints an advisory Conventional Commits note. Author and committer identity are never touched.

**Examples:**

```bash
memnoth commit-msg --file .git/COMMIT_EDITMSG
```

**Required arguments:**

- `--file` (string) — Commit message file Git passed to the hook

**Optional arguments:**

- `--strict` (bool) — Refuse the commit instead of rewriting the file (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth automation action init`

Generate GitHub Actions workflow for CI

**Examples:**

```bash
memnoth automation action init --kg-index
```

**Optional arguments:**

- `--name` (string) — Project name (defaults to directory name) (default: "")
- `--kg-index` (bool) — Include kg index step in workflow (default: false)
- `--sync` (bool) — Include cloud sync step in workflow (default: false)
- `--force` (bool) — Overwrite existing workflow (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth automation ci detect`

Detect CI environment

**Examples:**

```bash
memnoth automation ci detect
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth automation ci index`

Index code graph in CI

**Examples:**

```bash
memnoth automation ci index --full
```

**Optional arguments:**

- `--full` (bool) — Full re-index (ignore incremental) (default: false)
- `--no-embed` (bool) — Skip embedding generation (default: false)
- `--sync` (bool) — Also sync to cloud after indexing (default: false)
- `--force` (bool) — Force run even outside CI (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## BACKUP-DRILLS

### `memnoth backup-drills`

Backup/DR drill over one JSON argument: tombstones and later deletions are replayed, never resurrected by a restore

**Examples:**

```bash
memnoth backup-drills '{"backup":{"id":"b1","subjects":["a","b"],"tombstones":["b"]},"deleted":[]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an optional op (restore by default), a backup of {id, subjects, tombstones} and a deleted string array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## BENCHMARK-ARENA

### `memnoth benchmark-arena`

Admit benchmark-arena bundle entries over JSON bundles: SHA-256 and honest-denominator gate only, no benchmark is run

**Examples:**

```bash
memnoth benchmark-arena --bundle arena.json
```

**Optional arguments:**

- `--bundle` (string) — JSON bundle file to read: an array of entries, or an object with an entries array; repeatable
- `--input` (json) — Inline bundle JSON: an array of {runner, report, sha256} entries, or an object with an entries array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## BILLING

### `memnoth cloud billing`

Manage cloud billing and payment methods

**Examples:**

```bash
memnoth cloud billing
```

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth billing invoices`

Show billing history / invoices link

**Examples:**

```bash
memnoth billing invoices
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth billing plan`

Show current plan and quotas

**Examples:**

```bash
memnoth billing plan
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth billing limits`

Show rate limits and quotas

**Examples:**

```bash
memnoth billing limits
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

## BILLING-AUTHORITY

### `memnoth billing-authority`

CLI-side billing-authority receipt checker over supplied evidence: grades a supplied actor/action pair by named money rule; moves no money and provisions nothing

**Examples:**

```bash
memnoth billing-authority '{"actor":{"role":"owner","key_scope":"write","key_bound":false},"action":"money_write"}'
```

**Required arguments:**

- `--input` (json) — JSON object with an actor object (role, key_scope, key_bound) and an action string

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## BITEMPORAL-PROOF

### `memnoth bitemporal-proof`

Seal or verify a bi-temporal proof pack from one JSON argument

An assertion object {valid_ms, known_ms, claim} is sealed into a canonical proof pack authenticated with HMAC-SHA256 under the shared secret; a pack carrying a tag field is verified offline instead and only the verdict is returned. The secret comes from --secret or $MEMNOTH_PROOF_SECRET and is never printed.

**Examples:**

```bash
memnoth bitemporal-proof '{"valid_ms":1,"known_ms":2,"claim":"…"}' --secret <SECRET>
```

**Required arguments:**

- `--assertion` (json) — Assertion JSON to seal, or proof-pack JSON (with tag) to verify

**Optional arguments:**

- `--secret` (string) — Shared secret for HMAC-SHA256 (or $MEMNOTH_PROOF_SECRET) (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## BLAST-RADIUS-V2

### `memnoth blast-radius-v2`

Blast-radius v2 kernel over one edges JSON argument: bounded reverse reachability over caller-supplied evidenced edges; not the full index-backed subsystem or a pilot gate

**Examples:**

```bash
memnoth blast-radius-v2 '{"target":"sym","depth":1,"edges":[]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a target, an optional depth, and an edges array of id/source/target/kind/evidence rows

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## BRANCH-TOURNAMENTS

### `memnoth branch-tournaments`

Rank speculative branches by quality per token; zero-token branches are refused, nothing written

**Examples:**

```bash
memnoth branch-tournaments --branches '[["a",10,5]]'
```

**Required arguments:**

- `--branches` (json) — JSON array of [name, quality, tokens] triples, or name/quality/tokens objects

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## BREAKING-ORACLE

### `memnoth breaking-oracle`

Breaking-change oracle over one JSON argument: removed or reshaped capabilities break, additions pass, unreadable evidence is unknown

**Examples:**

```bash
memnoth breaking-oracle '{"before":"vault search","after":"vault search\nkg status"}'
```

**Required arguments:**

- `--input` (json) — JSON object: before and after declaration strings, one capability per line

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## BTW

### `memnoth btw`

Side question; not persisted in the transcript

**Examples:**

```bash
memnoth btw <question>
```

**Required arguments:**

- `--question` (string) — The side question

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## BUDGET

### `memnoth budget`

Show token budget usage

**Examples:**

```bash
memnoth budget
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CALIBRATION

### `memnoth calibration`

Empirical calibration bins from labelled outcomes (report only; promotes nothing)

**Examples:**

```bash
memnoth calibration --labels '[{...}]'
```

**Required arguments:**

- `--labels` (json) — JSON array of labelled observations

**Optional arguments:**

- `--outcomes` (json) — Optional JSON array of verified outcomes for the no-promotion check

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CALLS-LEFT

### `memnoth calls-left`

Calls-left receipt over balance, per-call and displayed JSON: derived by integer division of the ledger balance by the caller-supplied per-call charge; a zero charge is 0

**Examples:**

```bash
memnoth calls-left '{"balance_micros":1000,"per_call_micros":250,"displayed":4}'
```

**Optional arguments:**

- `--input` (json) — JSON object with balance_micros, per_call_micros and optional displayed
- `--balance_micros` (integer) — Ledger balance in micros; wins over input.balance_micros
- `--per_call_micros` (integer) — Per-call charge in micros; wins over input.per_call_micros
- `--displayed` (integer) — Displayed calls-left count to reconcile; wins over input.displayed

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CAPABILITY-AUCTIONS

### `memnoth capability-auctions`

Capability auction over one JSON argument: highest bid wins, ties go to the smaller bidder name

**Examples:**

```bash
memnoth capability-auctions '{"bids":[["alpha",10],["beta",50]]}'
```

**Required arguments:**

- `--input` (json) — JSON object: bids array of [name, amount] pairs or {name, amount} objects

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CAPABILITY-RECEIPT

### `memnoth capability-receipt`

Hosted capability receipt over one scopes/meter/charged JSON argument: capability holds only when scopes are present and the charged amount equals the meter definition; any token-secret field is ignored and never echoed

**Examples:**

```bash
memnoth capability-receipt '{"token_scopes":["hosted:call"],"per_call_micros":41,"unit":"micros_per_call","charged_micros":41}'
```

**Required arguments:**

- `--input` (json) — JSON object with token_scopes (or scopes), per_call_micros, unit and charged_micros, flat or nested under meter; a token_secret field is ignored

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CAPSULE-SEAL

### `memnoth capsule-seal`

Offboarding time capsule over one items/canary JSON argument: items are sealed, canary leaks counted, and a sealed item revived only when named

**Examples:**

```bash
memnoth capsule-seal '{"items":["a"],"canary":"tok","scan":["clean"],"revive":"a"}'
```

**Required arguments:**

- `--input` (json) — JSON object with an items array of names, an optional canary token, an optional scan of strings and an optional revive name

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CATALOGUE-ENTRY

### `memnoth catalogue-entry`

Catalogue entry translation over one JSON argument: an npm entry is accepted only when pinned to an exact version, an http entry passes through as-is, and every other transport is refused by name

**Examples:**

```bash
memnoth catalogue-entry '{"name":"docs@1.2.3","transport":"npm","pinned":true}'
```

**Required arguments:**

- `--input` (json) — JSON object with name and transport strings and an optional pinned boolean (defaults to false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CATALOGUE-PROBE

### `memnoth catalogue-probe`

Signed catalogue feed probe over one feed JSON argument: a feed is live only when signed, reachable and carrying entries; anything else is refused by its named kill criterion

**Examples:**

```bash
memnoth catalogue-probe '{"signed":true,"reachable":true,"entries":3}'
```

**Required arguments:**

- `--input` (json) — JSON object: signed and reachable booleans plus a non-negative integer entries count

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CAUSAL-TIER-GATE

### `memnoth causal-tier-gate`

Causal tier-and-backtest gate over one JSON argument: tiers come from evidence flags, never a fused confidence value, and blind backtest agreement travels with its denominator

**Examples:**

```bash
memnoth causal-tier-gate '{"candidates":[{"id":"c1","in_window":true,"cochange":true,"typed_path":true,"confounders_run":true,"open_confounders":0,"intervention_run":true,"flipped":true,"placebo_nonflip":true,"confidence":0.9}],"backtest":[{"case":"b1","top_path":"c1","accepted_fix":"c1"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a candidates array of {id, in_window, cochange, typed_path, confounders_run, open_confounders, intervention_run, flipped, placebo_nonflip, confidence} rows and a backtest array of {case, top_path, accepted_fix} rows

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CD

### `memnoth cd`

Change this session's working directory

**Examples:**

```bash
memnoth cd ../other
```

**Optional arguments:**

- `--directory` (string) — Absolute path, path relative to the session root, ~, leading %VAR%/$VAR, or - for previous

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## CHANGE-SIMULATION

### `memnoth change-simulation`

Simulate a change over before/after declaration snapshots: added, removed and changed rows joined by declared name, each with a before/after witness; ambiguous identities are skipped, never guessed

**Examples:**

```bash
memnoth change-simulation '{"before":["fn alpha(i32) {}"],"after":["fn alpha(i64) {}","fn beta() {}"]}'
```

**Optional arguments:**

- `--input` (json) — JSON object with before and after arrays of declaration strings
- `--before` (json) — Before snapshot as a JSON array of declaration strings; explicit --before wins over the positional object
- `--after` (json) — After snapshot as a JSON array of declaration strings; explicit --after wins over the positional object

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CHARTER-GATE

### `memnoth charter-gate`

Data-trust charter gate over charters JSON: the trust stays live only with two distinct signed organisations and a funded pool; a kill names each failed gate

**Examples:**

```bash
memnoth charter-gate '{"charters":[{"org":"acme","signed":true,"funded":true},{"org":"globex","signed":true,"funded":false}]}'
```

**Required arguments:**

- `--input` (json) — An array of {org, signed, funded} rows, or an object with a charters array; a blank org never counts as a signer

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CLAIM-GATE

### `memnoth claim-gate`

CLI-side claim-gate receipt checker over supplied evidence: names each ungated claim by lane and claim; not cloud enforcement and not proof a gate passed

**Examples:**

```bash
memnoth claim-gate '{"claims":[{"lane":"mcp","claim":"shipped","gated":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an optional claims array of {lane, claim, gated} rows; every ungated claim is named in the receipt

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CLAIM-REVISION

### `memnoth claim-revision`

Claim-revision alignment over one JSON argument: a document claim is current only when a lane receipt at the same revision backs it, and every mismatch is named

**Examples:**

```bash
memnoth claim-revision '{"claims":[{"lane":"mcp","revision":1,"shipped":true}],"receipts":[{"lane":"mcp","revision":1,"shipped":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with claims and receipts arrays of {lane, revision, shipped} rows

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CLIFF-CONCIERGE

### `memnoth cliff-concierge`

Cliff concierge over one JSON argument: every wave must complete at or before its own cliff deadline

**Examples:**

```bash
memnoth cliff-concierge '{"now_ms":100,"waves":[{"id":"w1","deadline_ms":200,"completed_at_ms":150}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a now_ms non-negative integer and a waves array of {id, deadline_ms, completed_at_ms} rows

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CLIFF-IDENTITY-PROBE

### `memnoth cliff-identity-probe`

Cliff identity probe over one probes/deadline JSON argument: identity holds only when a repo re-resolved to the same vault at two distinct times at or before the cliff deadline

**Examples:**

```bash
memnoth cliff-identity-probe '{"deadline_ms":100,"probes":[{"repo":"r","vault":"v","at_ms":10},{"repo":"r","vault":"v","at_ms":20}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with deadline_ms and a probes array of {repo, vault, at_ms} objects

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CLINE-WRITER

### `memnoth cline-writer`

Merge one server into existing settings JSON text from server and argv JSON: flat transport fields on the new entry, every other server and setting preserved

**Examples:**

```bash
memnoth cline-writer '{"existing":"{}","server":"memnoth","argv":["memnoth","mcp","serve"]}'
```

**Optional arguments:**

- `--input` (json) — JSON object with server, argv and optional existing settings text
- `--existing` (string) — Existing settings JSON text; wins over input.existing
- `--server` (string) — Server name; wins over input.server
- `--argv` (json) — Command and arguments as a JSON array of strings; wins over input.argv

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CLOUD

### `memnoth cloud login`

Authenticate with memnoth cloud

**Examples:**

```bash
memnoth cloud login --provider github
```

**Optional arguments:**

- `--provider` (enum) — Auth provider: github, zitadel, oidc (default: "github")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth cloud logout`

Revoke cloud credentials and sign out

**Examples:**

```bash
memnoth cloud logout
```

**Overlay:** `Confirm` | **Danger:** `LocalWrite` | **Auth:** `Cloud`

---

### `memnoth cloud status`

Show cloud authentication and sync status

**Examples:**

```bash
memnoth cloud status
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth cloud sync`

Sync local vault and graph to cloud

**Examples:**

```bash
memnoth cloud sync --direction up
```

**Optional arguments:**

- `--full` (bool) — Full sync including history (default: false)
- `--direction` (enum) — Sync direction: up, down, both (default: "both")

**Overlay:** `Wizard` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth cloud profile`

Manage cloud profile settings

**Examples:**

```bash
memnoth cloud profile default
```

**Required arguments:**

- `--name` (string) — Profile name

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth cloud billing`

Manage cloud billing and payment methods

**Examples:**

```bash
memnoth cloud billing
```

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

## CODE

### `memnoth why`

Why this code is like this: belief, code, and supersession chain

**Examples:**

```bash
memnoth why rate_limit
```

```bash
memnoth why rate_limit --at 2026-09-01
```

**Required arguments:**

- `--symbol` (string) — Symbol to explain

**Optional arguments:**

- `--at` (string) — Read the vault as it stood at WHEN (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth impact`

What breaks if this changes: exact and likely callers, tests

**Aliases:** `kg.impact`

**Examples:**

```bash
memnoth impact rate_limit
```

```bash
memnoth impact --diff
```

**Required arguments:**

- `--symbol` (string) — Symbol or file whose blast radius to measure

**Optional arguments:**

- `--depth` (string) — How many reference hops to follow (default: "2")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## COMMUNITY-GOVERNANCE

### `memnoth community-governance`

Community/supply governance over one JSON argument: policies are counted against their total and audits past their cadence are named overdue

**Examples:**

```bash
memnoth community-governance '{"policies":[{"id":"oss-policy","published":true,"cadence_days":30,"last_audit_ms":0}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a policies array of {id, published, cadence_days, last_audit_ms} rows and an optional now_ms clock reading

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## COMPACT

### `memnoth compact`

Compact context, keeping exact facts

**Examples:**

```bash
memnoth compact
```

**Optional arguments:**

- `--focus` (string) — What to focus the compaction on

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## COMPARISON-PAGES

### `memnoth comparison-pages`

Comparison pages over rows JSON: dated rows render with their evidence date exactly as given; undated rows are named as gaps with winner, loser and evidence withheld

**Examples:**

```bash
memnoth comparison-pages '[{"topic":"retries","winner":"capped","loser":"unbounded","evidence":"2026-09-01","dated":true}]'
```

**Optional arguments:**

- `--rows` (json) — Rows as a JSON array of {topic, winner, loser, evidence, dated} objects, or an object with a rows array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## COMPLETION

### `memnoth completion install`

Install shell completions for memnoth

**Examples:**

```bash
memnoth completion install --shell zsh
```

**Optional arguments:**

- `--shell` (enum) — Shell: bash, zsh, fish, powershell (default: "bash")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth completion show`

Print shell completions for memnoth

**Examples:**

```bash
memnoth completion show --shell bash
```

**Optional arguments:**

- `--shell` (enum) — Shell: bash, zsh, fish, powershell (default: "bash")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## COMPLETION-PARITY

### `memnoth completion-parity`

Completion parity over one JSON argument: a completion generated for every expected shell and no extra shell; missing and phantom shells are both named

**Examples:**

```bash
memnoth completion-parity '{"generated":["bash"],"expected":["bash"]}'
```

**Optional arguments:**

- `--input` (json) — JSON object with generated and expected shell arrays
- `--generated` (json) — Generated shells as a JSON array of strings; wins over input.generated
- `--expected` (json) — Expected shells as a JSON array of strings; wins over input.expected

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CONFIDENTIAL-GATE

### `memnoth confidential-gate`

Confidential-compute measured-cost ship/kill gate over one JSON argument: ships only when enough samples are measured within the baseline, zero samples hold honestly

**Examples:**

```bash
memnoth confidential-gate '{"cost_micros":3000,"baseline_micros":200,"n":30}'
```

**Required arguments:**

- `--input` (json) — JSON object with cost_micros (total over n samples), baseline_micros (per-sample baseline) and n (sample count)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CONFIG

### `memnoth config get`

Get a configuration value

**Examples:**

```bash
memnoth config get provider.model
```

**Required arguments:**

- `--key` (string) — Configuration key (dot-notation)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth config set`

Set a configuration value

**Examples:**

```bash
memnoth config set provider.model claude-sonnet-4-5
```

**Required arguments:**

- `--key` (string) — Configuration key (dot-notation)
- `--value` (string) — Configuration value

**Overlay:** `Confirm` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth config list`

List all configuration values

**Examples:**

```bash
memnoth config list
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth config explain`

Explain where a configuration value comes from

Names the layer that supplies a key's effective value (config file, environment, or default), whether another layer overrides the file, and the command that would change it.

**Examples:**

```bash
memnoth config explain provider.model
```

**Required arguments:**

- `--key` (string) — Configuration key (dot-notation)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth version`

Print the version, build target and commit

The same version `--version` prints, with the build target and commit in `--json` so a bug report can name the exact artifact.

**Examples:**

```bash
memnoth version
```

```bash
memnoth version --json
```

**Optional arguments:**

- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth bench`

Run proof benchmarks (MTS-60, TRS, KG)

Run a pinned model against a committed task suite N times and report a 95% bootstrap confidence interval. Outputs a scoreboard JSON and an ablation matrix.

**Examples:**

```bash
memnoth bench run --suite mts --json
```

**Optional arguments:**

- `--suite` (string) — Benchmark suite: mts, trs, kg (default: "mts")
- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth help`

Print help, including hidden verbs with --all

`help` renders the visible surface, `help <verb>` renders one verb, and `help --all` lists every verb the build accepts, marking the hidden ones.

**Examples:**

```bash
memnoth help
```

```bash
memnoth help vault
```

```bash
memnoth help --all
```

**Optional arguments:**

- `--verb` (string) — Verb to describe (default: "")
- `--all` (bool) — Include hidden verbs (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth schema`

Print the command registry as JSON

The machine-readable form of every command specification, for generated clients and drift checks. `--check --output <file>` fails when the committed file disagrees with the registry.

**Examples:**

```bash
memnoth schema
```

```bash
memnoth schema --check --output docs/cli/schema.json
```

**Optional arguments:**

- `--output` (string) — Write to this file instead of stdout (default: "")
- `--check` (bool) — Compare --output against the registry (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CONFIG-LAYERS

### `memnoth config-layers`

Config profile layering over env/project/user JSON: env wins, a project value counts only when the folder is trusted, and an untrusted project is named as skipped rather than silently ignored

**Examples:**

```bash
memnoth config-layers '{"env":"prod","project":"dev","project_trusted":false,"user":"work"}'
```

**Required arguments:**

- `--input` (json) — JSON object with optional env, project, user, project_trusted and save_next fields; blank layers count as unset

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CONFIG-MIGRATION

### `memnoth config-migration`

Versioned config migration over old/new JSON: saved user entries are preserved, only named edits override, and each transaction retains a snapshot of the prior intent

**Examples:**

```bash
memnoth config-migration '{"old":{"version":1,"entries":{"theme":"dark"}},"edits":{"theme":"light"}}'
```

**Required arguments:**

- `--input` (json) — JSON object with an old intent (or top-level version/entries), optional new_version, edits and prior_snapshots

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CONNECT-FLOW

### `memnoth connect-flow`

MCP connect-flow receipt over steps JSON: a host is green only when previewed, written and probed, and rollback is owed only after a write

**Examples:**

```bash
memnoth connect-flow '{"steps":[{"host":"host-a","previewed":true,"written":true,"probed_ok":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an optional steps array of {host, previewed, written, probed_ok} rows; missing flags default to false

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CONSENT-RECEIPTS

### `memnoth consent-receipts`

Check, revoke or list consent receipts for retrieval; a revoked receipt vetoes retrieval at every later clock

**Examples:**

```bash
memnoth consent-receipts '{"action":"list","consents":[]}'
```

**Required arguments:**

- `--input` (json) — JSON object: action (check, revoke or list), subject, now_ms, consents array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CONSOLE-CORRECTNESS

### `memnoth console-correctness`

Console correctness over one JSON argument: transcript visibility and the switch-org decision are recorded in an audit read with an explicit allow or deny

**Examples:**

```bash
memnoth console-correctness '{"route_responds":true,"cli_responds":true,"role":"viewer","target_private_to_role":false}'
```

**Required arguments:**

- `--input` (json) — JSON object with route_responds, cli_responds, role and target_private_to_role fields

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CONSOLIDATION-SCHEDULER

### `memnoth consolidation-scheduler`

Order consolidation proposals by a named policy from items JSON: propose only, team and org rows held, nothing committed

**Examples:**

```bash
memnoth consolidation-scheduler --items '[["team/alpha",9],["personal/a",2]]' --policy priority
```

**Optional arguments:**

- `--input` (json) — JSON object with an items array and a policy string; explicit --items and --policy win over --input
- `--items` (json) — JSON array of [id, score] pairs or {id, score} objects (weight accepted for score)
- `--policy` (string) — Policy name: priority, recency, age, id and their aliases; an unknown policy is refused

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CONTEXT

### `memnoth context-compile`

Compile a task-context manifest into shown and trimmed pieces

Reads a task-context manifest JSON, lowers its candidates against the named target under the requested token budget, and returns one receipt per candidate: shown with its token charge and provenance, or skipped with the core's trim reason. Exact facts are preserved.

**Examples:**

```bash
memnoth context-compile --manifest manifest.json
```

**Required arguments:**

- `--manifest` (string) — Path to the task-context manifest JSON

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth context-verify`

Re-derive a settled turn's context receipt from its session file

Reads one settled turn from a session tape, re-hashes its recorded layer pieces, and reports whether the recorded prefix hash re-derives exactly. The report carries hashes, counts and reason labels only. Exits non-zero when the verdict is not rederived.

**Examples:**

```bash
memnoth context-verify session.jsonl
```

```bash
memnoth context-verify session.jsonl --turn 0
```

**Required arguments:**

- `--session` (string) — Path to the .jsonl session file holding the settled turn

**Optional arguments:**

- `--turn` (integer) — Zero-based receipt index; omitted selects the most recent settled turn

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CONTEXT-ACCESS-AUDIT

### `memnoth context-access-audit`

Show the context access audit ledger, recording the read itself

**Examples:**

```bash
memnoth context-access-audit
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CONTEXT-LOADER

### `memnoth context-loader`

Context loader precedence over files JSON: files ordered root first by path depth, stable within a depth, provenance named per piece; an empty file list is an honest empty load

**Examples:**

```bash
memnoth context-loader '{"files":[{"path":"crates/foo/AGENTS.md","content":"nested rules"},{"path":"AGENTS.md","content":"root rules"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a files array of {path, content} objects (or [path, content] pairs)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CONTINUE-BLOCK

### `memnoth continue-block`

Render one standalone YAML server block from server JSON: name, command and a per-server working directory line, env references only, no existing document touched

**Examples:**

```bash
memnoth continue-block '{"server":{"name":"memnoth","command":"memnoth-mcp serve","cwd":"/work/project","env_refs":["MEMNOTH_API_KEY"]}}'
```

**Optional arguments:**

- `--input` (json) — Server as a JSON object, flat or under a server key, with name, command, optional cwd and env_refs
- `--server` (string) — Server as a JSON object, or a plain server name; wins over input
- `--name` (string) — Server name; wins over server.name
- `--command` (string) — Server command; wins over server.command
- `--cwd` (string) — Per-server working directory; wins over server.cwd
- `--env_refs` (json) — Env references as a JSON array of strings; wins over server.env_refs

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CONTRADICTIONS

### `memnoth contradictions`

Surface contradictory claims by negation from claims JSON: both sides named verbatim and left unmerged until a human resolution records kept and dropped ids

**Examples:**

```bash
memnoth contradictions '{"claims":[{"id":"c1","text":"the service is up"},{"id":"c2","text":"the service is not up"}]}'
```

**Optional arguments:**

- `--input` (json) — Claims JSON: bare array of {id, text} objects, or an object with a claims array plus optional keep_id and drop_id
- `--claims` (json) — Claims JSON as an alternative to the positional argument; explicit claims wins

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CORRUPTION-FIXTURE

### `memnoth corruption-fixture`

Planted-corruption check over one edges JSON argument: placeholder edges are named by endpoint; a graph carrying one must not be answered from

**Examples:**

```bash
memnoth corruption-fixture '{"edges":[{"from":"parser","to":"ast","kind":"contains"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an edges array of {from, to, kind} objects and an optional plant boolean

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## COST-AUTOPILOT

### `memnoth cost-autopilot`

Cost autopilot savings over one tasks JSON argument: pilot savings derived from measured baseline and autopilot charges, labelled derived with its denominator; nothing forecast

**Examples:**

```bash
memnoth cost-autopilot '{"tasks":[{"task":"pilot","baseline_micros":1000,"autopilot_micros":400}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a tasks array of {task, baseline_micros, autopilot_micros} entries, or the bare tasks array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## COST-GROUNDING

### `memnoth cost-grounding`

Per-call figure grounding over one JSON argument: only counter-sourced figures with a non-zero call denominator are grounded, and the per-call value is derived from supplied totals

**Examples:**

```bash
memnoth cost-grounding '{"figures":[{"id":"hosted-mcp","source":"counter","calls":10,"total_units":100}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a figures array of {id, source, calls, total_units} rows; source must be a real counter

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## COUNTERFACTUAL

### `memnoth counterfactual`

Replay a named branch over a named trunk state

Reads a named scenario document, replays the branch overlay over the trunk declarations, and returns a receipt whose hash is a deterministic function of the recorded fields alone. Writes nothing.

**Examples:**

```bash
memnoth counterfactual --scenario scenario.json --trunk main@7 --branch port-fix
```

**Required arguments:**

- `--scenario` (string) — Path to a mn-counterfactual/1 scenario document
- `--trunk` (string) — Name of the trunk state to fork from
- `--branch` (string) — Name of the branch overlay to replay

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## COVERAGE-ENVELOPE

### `memnoth coverage-envelope`

Coverage envelopes over one shards JSON argument: per-language and per-shard ratios travel with their denominators and an overstating shard is refused

**Examples:**

```bash
memnoth coverage-envelope '{"shards":[{"name":"core","repo":"cli","language":"rust","files":10,"covered_files":8}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a shards array of {name, repo, language, files, covered_files} rows; covered_files must not exceed files

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CREDENTIAL-CONFINEMENT-RECEIPT

### `memnoth credential-confinement-receipt`

CLI-side credential-confinement receipt checker over supplied evidence: grades caller-supplied lanes against one credential by named reason; resolves no principal and serves no request; not cloud enforcement and not proof a gate passed

**Examples:**

```bash
memnoth credential-confinement-receipt '{"key_project":null,"key_scope":"write","lanes":[{"id":"lane-1","project_id":"p1","write":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with key_project and key_scope (each string or null) and a lanes array of {id, project_id, write} objects

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CROSS-HOST-NAMESPACE

### `memnoth cross-host-namespace`

Resolve a committed repo binding to the one namespace vault it names; an unbound directory fails closed with no fallback vault

**Examples:**

```bash
memnoth cross-host-namespace --bindings '[{"repo":"/work/acme","vault":"acme-vault","hash":"h1"}]' --cwd /work/acme/src
```

**Optional arguments:**

- `--bindings` (json) — JSON array of {repo, vault, hash} bindings (or an object with a bindings array); explicit --bindings wins over --input
- `--cwd` (string) — Directory to resolve from; defaults to the workspace root
- `--input` (json) — JSON object with bindings and cwd as one argument

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CROSS-HOST-RECEIPTS

### `memnoth cross-host-receipts`

Reconcile per-host namespace receipts: two distinct hosts agreeing on vault key and binding hash are needed to claim one cross-host vault; a single host cannot claim that

**Examples:**

```bash
memnoth cross-host-receipts '[{"host":"host-a","vault_key":"acme-main","binding_hash":"h1"},{"host":"host-b","vault_key":"acme-main","binding_hash":"h1"}]'
```

**Required arguments:**

- `--input` (json) — An array of {host, vault_key, binding_hash} receipts (or three-string arrays), or an object with a receipts array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CUSTODY-BADGES

### `memnoth custody-badges`

Custody badges over one entries JSON argument: a slot badges keyed only when keyed with a non-blank env var name, otherwise blocked-until-keyed under its name; names only, never values

**Examples:**

```bash
memnoth custody-badges '{"entries":[{"name":"service-api-key","env_key":"SERVICE_API_KEY","keyed":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an entries array of {name, env_key, keyed} objects, or one entry shape the core accepts

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CUSTODY-GRANTS

### `memnoth custody-grants`

Local custody drift board over one grants JSON argument: a grant is suspended when its pinned digest differs from the observed one and no secret value is ever reported

**Examples:**

```bash
memnoth custody-grants '{"grants":[{"name":"g1","secret":"slot-a","pinned":"d1","observed":"d1"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a grants array of {name, secret, pinned, observed} rows, or a single grant object, or a bare grant; a literal secret field is refused by name

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CUSTOMER-ISOLATION

### `memnoth customer-isolation`

Customer context-bundle isolation over one JSON argument: zero cross-customer leakage, checked conservatively against a roster; any foreign name is a leak and is refused

**Examples:**

```bash
memnoth customer-isolation '{"bundle":{"customer":"acme","records":[{"owner":"acme","content":"note"}]},"roster":["acme"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a bundle (customer plus records of {owner, content}) and a roster array of customer names

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DEAD-RESURRECTION

### `memnoth dead-resurrection`

Stage dead symbols as owner-labelled proposals, or accept one as its owner; staging alone never revives a symbol

**Examples:**

```bash
memnoth dead-resurrection '{"op":"stage","symbols":["alice:dead_fn"]}'
```

**Required arguments:**

- `--input` (json) — JSON object: {op: stage, symbols: [...]} or {op: accept, staged: [...], name: ...}

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DEADMAN-SWITCH

### `memnoth deadman-switch`

Dead-man switch over one switch JSON argument: release needs a reached deadline, an heir who acted and at least one named heir; the timer alone never releases a key

**Examples:**

```bash
memnoth deadman-switch '{"switch":{"deadline_ms":1,"heirs":["h1"]},"now_ms":2,"released_by_heir":true}'
```

**Required arguments:**

- `--input` (json) — JSON object with a switch (deadline_ms, heirs, heartbeats) and op check or heartbeat; now_ms and released_by_heir gate any release

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DECISION-LINEAGE

### `memnoth decision-lineage`

Decision lineage titled superset over one decisions JSON argument: titled decisions whose outcomes close them and a named reopen reopens a decision, counted in a receipt

**Examples:**

```bash
memnoth decision-lineage '{"decisions":[{"id":"d1","title":"choice","at_ms":1,"outcome":"done"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a decisions array of {id, title, at_ms, outcome, reopened} rows and an optional reopen_id to reopen one decision

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DECISION-POINT

### `memnoth decision-point`

Decision point over tier/autonomy JSON: deny, allow or ask from the consent tier and autonomy level; an unknown tier or autonomy word fails closed to deny

**Examples:**

```bash
memnoth decision-point '{"tier":2,"autonomy":"auto"}'
```

**Required arguments:**

- `--input` (json) — JSON object with a tier number (0..=3) and an autonomy string (ask, accept-edits/accept or auto)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DELEGATION

### `memnoth delegate`

Delegate a task to a scoped subagent

**Examples:**

```bash
memnoth delegate scout map auth entry points
```

**Required arguments:**

- `--name` (string) — Agent name
- `--task` (string) — Task description

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

## DELEGATION-DOORS

### `memnoth delegation-doors`

Delegation doors over door/write JSON: the model, TUI and headless doors all resolve to the one session delegator, and delegated memory persists only by committing a slice

**Examples:**

```bash
memnoth delegation-doors '{"door":"model","write":"commit_slice"}'
```

**Required arguments:**

- `--input` (json) — JSON object with a door string (model, tui or headless) and an optional write string

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DELEGATION-PROVENANCE

### `memnoth delegation-provenance`

Walk a subagent delegation chain and its grant budget

Reads delegation links as JSON (an object with a links array, or a bare links array; each link carries parent, child and grant_ms), walks the root-to-leaf chain, and returns the chain, any orphans, and the chain-only grant budget. Writes nothing.

**Examples:**

```bash
memnoth delegation-provenance <JSON>
```

**Required arguments:**

- `--links` (json) — JSON object with a links array, or a bare links array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DELETION-CERTIFICATE

### `memnoth deletion-certificate`

Verifiable deletion certificates over one JSON argument: issue or verify

**Examples:**

```bash
memnoth deletion-certificate '{"op":"issue","subject":"subject-42","surfaces":["vault"],"secret":"..."}'
```

**Required arguments:**

- `--input` (json) — JSON object: op (issue or verify), subject and surfaces for issue, or certificate for verify, plus secret

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DEPRECATION-RADAR

### `memnoth deprecation-radar`

Deprecation radar over one tools JSON argument: tools nearing sunset named, dry run only, writes nothing

**Examples:**

```bash
memnoth deprecation-radar '{"tools":[["legacy-tool",30]]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a tools array of [name, days] pairs or {name, days} objects, plus optional threshold_days, migrate and target

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DEVICE-APPROVAL-RECEIPT

### `memnoth device-approval-receipt`

CLI-side device-approval receipt checker over supplied evidence: grades a supplied approver description and scope caps by named rule; approves no device and mints no credential; not cloud enforcement and not proof a gate passed

**Examples:**

```bash
memnoth device-approval-receipt '{"approver":{"guest":false,"key_project":null,"key_scope":"write","mcp_scope":false},"requested_scope":"write","approver_scope":"write","expires_at":"2030-01-01T00:00:00Z"}'
```

**Required arguments:**

- `--input` (json) — JSON object with an approver object (guest, key_project, key_scope, mcp_scope), requested_scope, approver_scope and an echoed expires_at string

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DIAGNOSTICS

### `memnoth doctor`

Report what is wired: paths, versions, profiles, clients

**Examples:**

```bash
memnoth doctor
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth drift`

Beliefs contradicted by current code/config/tests

**Examples:**

```bash
memnoth drift
```

```bash
memnoth drift --since 2026-01-01
```

**Optional arguments:**

- `--since` (string) — Only show contradictions since WHEN (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth simulate`

Dry-run plan with zero writes

**Examples:**

```bash
memnoth simulate rename foo to bar
```

```bash
memnoth simulate modify src/main.rs
```

**Required arguments:**

- `--change` (string) — Change to simulate: file path, symbol, or description

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DISCLOSURE-PROOF

### `memnoth disclosure-proof`

Selective-disclosure proof over one claims JSON argument: revealed claims carry values, withheld claims carry binding digests, and a denied claim is refused by name so no secret identity enters a bundle

**Examples:**

```bash
memnoth disclosure-proof '{"claims":[{"name":"email","value":"a@b","disclosure":"withhold"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a claims array of {name, value, disclosure} objects (reveal/withhold/denied) or the bare array; action present or verify

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DOCKER-IMPORT-PLAN

### `memnoth docker-import-plan`

Docker import plan over image, digest and tools JSON: planned only with a digest pinned to 64 hex characters and at least one tool; unpinned digests are refused by name, tools always listed sorted

**Examples:**

```bash
memnoth docker-import-plan '{"image":"tools-image","digest":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","tools":["read_file","write_file"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with image and digest strings and a tools array of strings; digest pinned means exactly 64 hex characters, optionally sha256:-prefixed

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DOCS

### `memnoth docs`

Generate Markdown documentation from command registry

Outputs all command specifications as Markdown. Use --output to write to a file, otherwise prints to stdout. `--check` compares the file against the registry and exits non-zero when they disagree.

**Examples:**

```bash
memnoth docs --output docs/cli/command-surface.md
```

```bash
memnoth docs --check --output docs/cli/command-surface.md
```

```bash
memnoth docs
```

**Optional arguments:**

- `--output` (string) — Output file path (default: stdout) (default: "")
- `--check` (bool) — Compare --output against the registry; exit non-zero when stale (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DOCS-DRIFT

### `memnoth docs-drift`

Documentation drift over one JSON argument: documented claims checked against current code text, every drifted claim named

**Examples:**

```bash
memnoth docs-drift '{"claims":[{"path":"guide.md","claim":"fn alpha()","code_ref":"alpha"}],"code":[["alpha","fn alpha()"]]}'
```

**Required arguments:**

- `--input` (json) — JSON object: claims array of {path, claim, code_ref} plus code as [code_ref, text] pairs or a code_ref-to-text map

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DOCS-MCP

### `memnoth docs-mcp`

Docs-as-MCP surface over one JSON argument: public pages are served, a private page behaves exactly as an unregistered path

**Examples:**

```bash
memnoth docs-mcp '{"action":"list","pages":[{"path":"pricing.md","public":true,"body":"Pricing"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a pages array of {path, public, body} objects plus a path to serve, or action list to enumerate public paths

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DREAMING

### `memnoth dreaming`

Human-gated dreaming over one JSON argument: propose, approve or recall drafts

**Examples:**

```bash
memnoth dreaming '{"action":"recall","drafts":[]}'
```

**Required arguments:**

- `--input` (json) — JSON object: action, drafts, plus content (propose) or id (approve)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DRIFT-ALARMS

### `memnoth drift-alarms`

Architecture drift alarms over one JSON argument: raise a rule, acknowledge its alarm, or suppress it for good

**Examples:**

```bash
memnoth drift-alarms '{"rules":["schema-split"],"actions":[{"op":"ack","rule":"schema-split"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object: rules array of rule names to raise, actions array of {op, rule} with op ack or suppress

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DUAL-HARNESS

### `memnoth dual-harness`

Dual-harness receipt over harnesses JSON: both harnesses must list the server and every env value must be an env reference, never a literal

**Examples:**

```bash
memnoth dual-harness '[{"kind":"terminal","listed":true,"env":{"API_KEY":"{env:MN_API_KEY}"}},{"kind":"editor","listed":true,"env":{}}]'
```

**Required arguments:**

- `--harnesses` (json) — Harnesses JSON array of {kind, listed, env} entries, or an object with a harnesses array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## EGRESS-REDACTOR

### `memnoth egress-redactor`

Egress redaction over text JSON: shaped secrets are replaced with a fixed placeholder and never echoed in the receipt or an error

**Examples:**

```bash
memnoth egress-redactor '{"text":"Authorization: Bearer synthetic-placeholder-value-0001"}'
```

**Optional arguments:**

- `--input` (json) — JSON object with a text string, or a bare JSON string
- `--text` (string) — Text to redact; wins over input.text

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## EMBED-GENERATOR

### `memnoth embed-generator`

Embed generator over one JSON argument: serialise a transport, version and pinned flag into an embed config with cache always off; an unpinned stdio spec is refused

**Examples:**

```bash
memnoth embed-generator '{"transport":"stdio","version":"0.2.0","pinned":true}'
```

**Required arguments:**

- `--input` (json) — JSON object with transport and version strings and an optional pinned boolean

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ENABLED-EMISSION

### `memnoth enabled-emission`

Enabled/timeout emission over one JSON object: enabled and timeout honoured exactly as given, snippet-only kinds labelled on every line

**Examples:**

```bash
memnoth enabled-emission '{"kind":"local","enabled":false,"timeout_ms":1500,"direct":true}'
```

**Optional arguments:**

- `--input` (json) — JSON object with kind, enabled, timeout_ms (alias timeout) and direct; explicit flags win
- `--kind` (string) — The kind being emitted
- `--enabled` (bool) — Whether the kind is enabled, emitted as given (default: false)
- `--timeout_ms` (string) — Timeout in milliseconds, emitted exactly as given including 0
- `--direct` (bool) — Whether the kind registers directly; omitted reads as snippet-only (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ENV

### `memnoth env`

Explain environment keys: names and provenance only, values never shown

**Examples:**

```bash
memnoth env --names-only
```

**Optional arguments:**

- `--names_only` (bool) — Render only key names, without provenance rows or precedence prose (default: false)
- `--dir` (string) — Directory to look for a .env file in (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ENV-CONTRACT

### `memnoth env-contract`

Host env contract over one JSON argument: merge updates into the existing env, refuse literal secrets by name

**Examples:**

```bash
memnoth env-contract '{"existing":{"PATH":"/bin"},"updates":{"TRACE":"debug"}}'
```

**Required arguments:**

- `--input` (json) — JSON object: optional existing and updates, each an object of string values or an array of [key, value] pairs

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## EPISTEMIC-CALIBRATION

### `memnoth epistemic-calibration`

Epistemic calibration over one samples JSON argument: Brier-score asserted vs calibrated confidence on held-out outcomes; a strictly lower calibrated mean beats, otherwise report-only

**Examples:**

```bash
memnoth epistemic-calibration '{"samples":[{"asserted":0.2,"calibrated":0.1,"outcome":false}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a samples array of {asserted, calibrated, outcome} rows; confidences are finite numbers in [0, 1] and outcome is a boolean

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ERASURE-RECEIPT

### `memnoth erasure-receipt`

CLI-side erasure receipt checker over supplied evidence: grades a caller-supplied purge plan against the erasure-honesty rule; erases and retains nothing; not cloud enforcement and not proof a gate passed

**Examples:**

```bash
memnoth erasure-receipt '{"plan":{"subject_hash":"h","certificate_digest":"d","backup_boundary":"b","has_raw_identifier":false,"has_reason_text":false,"tombstone_present":true,"lanes":[{"lane":"db","action":"purge_now","records_estimate":2,"measured":true,"label_claims_purged":true},{"lane":"backups","action":"expire_by_retention","records_estimate":3,"measured":true,"label_claims_purged":false}]}}'
```

**Required arguments:**

- `--input` (json) — JSON object with a plan object (subject_hash, certificate_digest, backup_boundary, has_raw_identifier, has_reason_text, tombstone_present) and a lanes array of {lane, action, records_estimate, measured, label_claims_purged} rows

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ERROR-ENVELOPE

### `memnoth error-envelope`

Parse-error envelope over text or error JSON: a missing argument keeps the parser wording, an unknown verb is named with a fix, both at the usage exit code

**Examples:**

```bash
memnoth error-envelope '{"text":"error: unrecognized subcommand valut"}'
```

**Optional arguments:**

- `--input` (json) — JSON object with text or error, or a {code, message, exit_code} error; explicit flags win
- `--text` (string) — Parser text to classify; wins over input.text
- `--error` (string) — Error text or JSON object to envelope; wins over input.error

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## EVAL-OPS

### `memnoth eval-ops`

Eval-ops bundle gate over one JSON argument: a rerun lands only on the exact bundle that was published

**Examples:**

```bash
memnoth eval-ops '{"frozen":[["case-1","first frozen prompt"]],"judge_grid":[["helpfulness",0.5]]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a frozen array of [id, content] pairs, an optional judge_grid of [name, weight] pairs, a hash and expected_hash

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## EVIDENCE

### `memnoth evidence-room`

Resolve buyer evidence claims; demote unresolved or expired ones

One JSON object: {"now_ms": ..., "claims": [{"id": ..., "artefact": ..., "expires_at_ms": ...}]}. Each claim resolves to its artefact or is demoted with a stable reason code; a demoted claim keeps its id, artefact slot and deadline. Writes nothing.

**Examples:**

```bash
memnoth evidence-room '{"now_ms":1800000000000,"claims":[{"id":"claim-7","artefact":"artefact:sha256:aaa","expires_at_ms":1800000060000}]}'
```

**Required arguments:**

- `--input` (json) — JSON object: now_ms plus a claims array of {id, artefact, expires_at_ms}

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## EVIDENCE-CHANGE-EXPIRY

### `memnoth evidence-change-expiry`

Evidence-change expiry over one JSON argument: the first differing observation expires a fact; no observations leave expiry undecided

**Examples:**

```bash
memnoth evidence-change-expiry '{"evidence_hash":"h0","observed":["h0","h1"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an evidence_hash string and an observed array of hashes; the first differing observation expires the fact

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## EVIDENCE-PACK

### `memnoth evidence-pack`

Regulatory evidence pack over one items JSON argument: one manifest names every item, a total, per-kind counts and an integrity digest that a later verify call can re-check

**Examples:**

```bash
memnoth evidence-pack '{"items":[{"id":"e1","kind":"proof","at_ms":1}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an items array of {id, kind, at_ms} rows or the bare array; action pack or verify with a pack to re-check

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## EXIT-RAMP

### `memnoth exit-ramp`

Import a code-index export as a reconciled receipt; secret-shaped records are quarantined by field name only

**Examples:**

```bash
memnoth exit-ramp export.json
```

**Required arguments:**

- `--path` (string) — Code-index export file to read and receipt

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## EXPERT-ROUTING

### `memnoth expert-routing`

Consent-aware routing of a question to candidate experts; declines are blameless and no ranking is emitted

**Examples:**

```bash
memnoth expert-routing --question 'How should we retry?' --subject retry-backoff --candidates a.okafor --declined m.rivera
```

**Required arguments:**

- `--question` (string) — The question being routed
- `--subject` (string) — The subject the question is about; scopes every pair

**Optional arguments:**

- `--candidates` (array) — Consented candidate names (comma-separated)
- `--declined` (array) — Candidate names who declined disclosure (comma-separated)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## EXPORT

### `memnoth export`

Export session transcript with tool calls and receipts

**Examples:**

```bash
memnoth export
```

**Optional arguments:**

- `--path` (string) — Where to write the export

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## EXTENSION

### `memnoth extension`

Extension management: new, list, uninstall, doctor

**Examples:**

```bash
memnoth extension list
```

**Optional arguments:**

- `--action` (string) — Subcommand: new, list, uninstall, doctor

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## FAILURE-RECOVERY

### `memnoth failure-recovery`

Sync failure-recovery idempotency gate over one attempt JSON: a duplicate call id is never re-executed, a connect timeout is retried, and an idle timeout is surfaced rather than recorded as applied

**Examples:**

```bash
memnoth failure-recovery '{"call_id":"call-1","connect_ms":10,"idle_ms":20,"connect_limit_ms":100,"idle_limit_ms":100}'
```

**Required arguments:**

- `--input` (json) — JSON object with call_id, connect_ms, idle_ms, connect_limit_ms, idle_limit_ms and an optional seen array of already-applied ids

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## FLEET-KERNEL

### `memnoth fleet-kernel`

Fleet kernel: integrate a worker only after verification

Names the spawn receipt for the spec in the JSON argument and integrates the worker only when verified is true and the id is a named spawn receipt. An unverified worker is refused. Writes nothing.

**Examples:**

```bash
memnoth fleet-kernel '{"spec":"worker-1","verified":true}'
```

**Optional arguments:**

- `--input` (json) — JSON object with a non-blank spec string and a boolean verified (default: {})

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## FOCUS-CONTRACT

### `memnoth focus-contract`

Focus contract over width/footers JSON: no invisible focus below 88 columns, and a footer that advertises a key which does not work is flagged by name

**Examples:**

```bash
memnoth focus-contract '{"width":88,"footers":[{"key":"tab","label":"tab pane","works":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an unsigned width and an optional footers array of {key, label, works} objects

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## FORGET-PROOF

### `memnoth forget-proof`

Forget verification: probe every named surface for a forgotten subject and name any surface still retaining it

**Examples:**

```bash
memnoth forget-proof --forgotten alice --surface vault:closed-row --surface kg:edge
```

**Required arguments:**

- `--forgotten` (string) — The forgotten subject to look for on every surface

**Optional arguments:**

- `--surface` (array) — A named surface as name:content; repeat for each surface to probe

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## FRAME-SCHEDULING

### `memnoth frame-scheduling`

Frame scheduling over mark/frame JSON ops: dirty regions drawn once in first-marked order, duplicate marks coalesced; an empty frame is reported empty

**Examples:**

```bash
memnoth frame-scheduling '{"marks":["body","header","body"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a marks array of region name strings (dirty and regions accepted as aliases), or the bare marks array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## FRESHNESS

### `memnoth freshness`

Evaluate one context freshness record: fresh or stale, with a reversible demote receipt

**Examples:**

```bash
memnoth freshness '{"owner":"session-42","ttl_ms":1000,"observed_at":10000,"now_ms":11000}'
```

**Required arguments:**

- `--freshness` (json) — Freshness JSON object: owner, ttl_ms and observed_at, plus optional now_ms

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## GLOSSARY

### `memnoth glossary`

Sync glossary terms from the local vault, or accept or decline one proposal

**Examples:**

```bash
memnoth glossary sync
```

**Optional arguments:**

- `--action` (enum) — sync, accept or decline (default: "sync")
- `--term` (string) — Normalized term (accept/decline) (default: "")
- `--scope` (string) — Team scope id; organization scope when omitted (default: "")
- `--by` (string) — Who attests (accept) or decides (decline) (default: "")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## GOAL

### `memnoth goal`

Set or show the session goal condition

**Examples:**

```bash
memnoth goal
```

**Optional arguments:**

- `--condition` (string) — The completion condition to set

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## GOOSE-WRITER

### `memnoth goose-writer`

Render and merge one YAML extensions entry from entry and existing JSON: existing lines preserved byte for byte, env references only, literals refused by name

**Examples:**

```bash
memnoth goose-writer '{"entry":{"name":"memnoth","transport":"stdio","argv":["memnoth","mcp","serve"],"env_refs":["MN_API_KEY"]}}'
```

**Optional arguments:**

- `--input` (json) — JSON object with an entry object and optional existing file text, or flat entry fields
- `--entry` (json) — Entry as a JSON object with name, transport, argv and env_refs; wins over input.entry
- `--existing` (string) — Existing file text; wins over input.existing
- `--name` (string) — Entry name; wins over the entry name
- `--transport` (string) — Entry transport; wins over the entry transport
- `--argv` (json) — Command and arguments as a JSON array of strings; wins over entry.argv
- `--env_refs` (json) — Env references as a JSON array of strings; wins over entry.env_refs

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## GOVERNANCE-ADDON

### `memnoth governance-addon`

Governance add-on attach rate over pilot teams JSON: the rate divides exactly the pilot teams supplied, with the denominator always reported; no teams means a null rate

**Examples:**

```bash
memnoth governance-addon '{"teams":[["alpha",true],["beta",false]]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a teams array of {id, attached} objects or [id, attached] pairs, or the bare teams array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## GOVERNED-DEFAULTS

### `memnoth governed-defaults`

Governed-defaults equality over one JSON argument: the advertised set must equal the callable set as sets, with no repeats on either side; a mismatch names both sides

**Examples:**

```bash
memnoth governed-defaults '{"advertised":["alpha","beta"],"callable":["alpha","beta"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with advertised and callable arrays of default names

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## GRAPH-QUERY

### `memnoth graph-query`

Graph-query precision floor over rows/floor/cap JSON: only rows at or above the precision floor are returned in input order, each naming its witness; a cap is labelled in the receipt, never applied silently

**Examples:**

```bash
memnoth graph-query '{"floor":"lexical","rows":[{"term":"alpha","precision":"unknown","witness":"w-alpha"},{"term":"beta","precision":"precise","witness":"w-beta"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a rows array of {term, precision, witness} objects, an optional floor (or precision_floor) string, an optional unsigned cap, and an optional revision string

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## GRAPH-SYNC-ROUNDTRIP

### `memnoth graph-sync-roundtrip`

Team graph-sync round trip over one JSON argument: canonical encode/decode must reproduce the supplied operations exactly, and duplicate or empty identities are refused by name

**Examples:**

```bash
memnoth graph-sync-roundtrip '{"operations":[{"id":"op-1","kind":"upsert"},{"id":"op-2","kind":"delete"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an operations array of {id, kind} rows; a missing or null array is an honest unverified receipt

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## GRAPH-TIME-MACHINE

### `memnoth graph-time-machine`

Graph time machine over one JSON argument: the most recent snapshot at or before at_ms, or found:false when every snapshot is still in the future

**Examples:**

```bash
memnoth graph-time-machine '{"at_ms":1500,"snapshots":[{"at_ms":1000,"state":{"node:a":"present"}},{"at_ms":2000,"state":{"node:a":"renamed"}}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with at_ms and a snapshots array of {at_ms, state} rows

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## GTM-PROGRAMMES

### `memnoth gtm-programmes`

GTM programmes readiness over programmes plus now_ms JSON: a programme counts only when it names a shipped proof artefact, gaps and overdue programmes are named by id, and an empty set is a gap, not a pass

**Examples:**

```bash
memnoth gtm-programmes '{"programmes":[{"id":"launch","artefact":"proof-a","cadence_days":7,"last_run_ms":1000}],"now_ms":2000}'
```

**Required arguments:**

- `--input` (json) — JSON object with a programmes array of {id, artefact, cadence_days, last_run_ms} rows plus optional now_ms; explicit --programmes/--now-ms win

**Optional arguments:**

- `--programmes` (json) — Programmes as a JSON array of programme rows (default: {})
- `--now_ms` (integer) — Clock reading in milliseconds to evaluate cadence against

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## GUEST-SHARING

### `memnoth guest-sharing`

Scoped guest or contractor sharing over one JSON argument: admit or deny with real expiry

**Examples:**

```bash
memnoth guest-sharing '{"grant":{"scope":"guest","expires_at_ms":2000},"now_ms":1000}'
```

**Required arguments:**

- `--input` (json) — JSON object with a grant object (scope, expires_at_ms) or the same fields flat, plus now_ms

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## HANDOFF

### `memnoth handoff`

Bundle a session for transfer to another machine

**Examples:**

```bash
memnoth handoff
```

**Optional arguments:**

- `--path` (string) — Where to write the bundle

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## HARNESS-COMPAT-MATRIX

### `memnoth harness-compat-matrix`

Report host compatibility against the bundled protocol manifest

**Examples:**

```bash
memnoth harness-compat-matrix --required-only
```

**Optional arguments:**

- `--protocol_version` (string) — Protocol revision to evaluate host handshakes against (default: "")
- `--required_only` (bool) — Restrict the matrix to the required first-wave hosts only (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## HEADLESS-REGISTRATION

### `memnoth headless-registration`

Apply idempotent headless registration intent from one JSON argument: no prompt, no terminal, conflicts named and never overwritten

**Examples:**

```bash
memnoth headless-registration '{"desired":[{"host":"ci-host","argv":["mn","mcp","serve"]}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with desired entries and optional existing entries, each with a host and argv array of strings

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## HEALTH-TIERS

### `memnoth health-tiers`

MCP server health tier over one probe JSON argument plus now_ms: the deepest tier the evidence proves, from unregistered to a successful call listing at least one tool

**Examples:**

```bash
memnoth health-tiers '{"registered":true,"server_up":true,"launched":true,"call_ok":true,"tools":3,"at_ms":1000,"now_ms":1500}'
```

**Required arguments:**

- `--input` (json) — JSON object with probe fields (registered, server_up, launched, call_ok, tools, at_ms) plus now_ms, or a nested probe object

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## HELP-DEDUPE

### `memnoth help-dedupe`

Help build-once dedupe over one rows JSON argument: one row per id, repeated identical text folded, conflicting text refused by name

**Examples:**

```bash
memnoth help-dedupe '{"rows":[{"id":"session","text":"open a session"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a rows array of {id, text} rows; an empty input builds nothing and claims no duplicates

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## HELP-DISCOVERY

### `memnoth help-discovery`

Help discovery over rows, q and all JSON: grouped and counted rows with shown plus hidden always equalling the total, keyword search over verbs and keywords, and hidden rows only when asked

**Examples:**

```bash
memnoth help-discovery '{"rows":[{"verb":"doctor","group":"inspect","hidden":false,"keywords":["check"]}],"q":"check"}'
```

**Required arguments:**

- `--input` (json) — JSON object with a rows array of {verb, group, hidden, keywords} rows plus optional q and all; --rows, --q and --all flags win

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## HOME

### `memnoth brief`

Session brief: primary action, pulse facts, quickstart

**Examples:**

```bash
memnoth brief
```

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

## HOOK-MATCHER

### `memnoth hook-matcher`

Hook matching over event, payload and hooks JSON: the first matching hook decides, no match allows by name, and a malformed verdict denies fail-closed

**Examples:**

```bash
memnoth hook-matcher '{"event":"tool-call","payload":"run ls","hooks":[{"event":"tool-call","matcher":"*","verdict":"allow"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with event and payload strings and an optional hooks array of {event, matcher, verdict} objects

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## HOOK-SCRUB-CORE

### `memnoth hook-scrub-core`

Verify one hardened hook request without executing it

Checks a scrubbed environment against an allowlist, requires a positive timeout, and compares the payload digest with the caller's hash. No process is started: executed is always false and tree-kill is stated as an obligation.

**Examples:**

```bash
memnoth hook-scrub-core '{"timeout_ms":1000}'
```

**Optional arguments:**

- `--input` (json) — JSON object with timeout_ms, env, payload and expected hash (default: {})

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## HOST-DISCOVERY

### `memnoth host-discovery`

Classify host candidates into Confirmed/Likely/Possible/Unknown from supplied evidence: no probing, every tier traced to named signals

**Examples:**

```bash
memnoth host-discovery '{"candidates":[{"path":"/opt/host","exists":true,"version_ok":true,"env_named":false}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with candidates array (or the array itself); each candidate has a non-blank path and boolean exists, version_ok and env_named signals

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## HOST-E2E-HARNESS

### `memnoth host-e2e-harness`

Per-host e2e harness over fixtures JSON: a host passes only when registered, tools and vault all answer; the receipt states that scoring is hermetic and names every failing host and aspect

**Examples:**

```bash
memnoth host-e2e-harness '{"fixtures":[{"host":"host-a","registered":true,"tools_ok":true,"vault_ok":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON array of fixtures, or an object with a fixtures array; each fixture has a host and the boolean aspects registered, tools_ok and vault_ok

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## HOST-FIXTURE-GATE

### `memnoth host-fixture-gate`

CLI-side bounded host-fixture gate over supplied evidence: grades caller-supplied host fixtures by distinct-host, dated-evidence and count rules; runs no host, opens no socket and reads no repository; an admissibility checker, NOT the full multi-host pilot proof

**Examples:**

```bash
memnoth host-fixture-gate '{"fixtures":[{"host":"host-a","evidence_date":"2026-12-01","result":"fail_closed"},{"host":"host-b","evidence_date":"2026-12-02","result":"fail_closed"},{"host":"host-c","evidence_date":"2026-12-03","result":"fail_closed"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a fixtures array of {host, evidence_date, result} rows, or a bare array of such rows or of [host, evidence_date, result] triples

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## HOST-RECIPE

### `memnoth host-recipe`

Render one embedded-host recipe from one JSON argument: env names only, as $NAME references, never verified at render

**Examples:**

```bash
memnoth host-recipe '{"host":"json-servers","argv":["mn","mcp","serve"],"env":{"MEMNOTH_MCP_TOKEN":"..."}}'
```

**Required arguments:**

- `--input` (json) — Recipe JSON object: host, argv and optional env (a name-to-value map, [name, value] pairs or {name, value} objects), or the same under a recipe key

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## HOST-TEMPLATES

### `memnoth host-templates`

Emit the canonical host-client config type matrix from one JSON argument: one kind or a reconciled matrix, with credential references only

**Examples:**

```bash
memnoth host-templates '{"action":"matrix"}'
```

**Required arguments:**

- `--input` (json) — JSON object with action (template or matrix), a kind for one template or a kinds array for a matrix

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## HOST-UPGRADE-MATRIX

### `memnoth host-upgrade-matrix`

Sync host upgrade matrix over cells JSON: broken cells are named as host@version/feature, features with any break are listed, and an empty matrix is reported empty rather than clean

**Examples:**

```bash
memnoth host-upgrade-matrix '{"cells":[{"host":"host-a","version":"1","feature":"kg","works":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON array of cells, or an object with a cells/entries/rows/matrix array; each cell is {host, version, feature, works} or a [host, version, feature, works] array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## HTTP-FALLBACK

### `memnoth http-fallback`

HTTP fallback typing over one JSON argument: type one entry from its transport and resolve its scope; stdio and http are accepted, any other transport or scope is refused by name

**Examples:**

```bash
memnoth http-fallback '{"kind":"example-server","transport":"stdio","scope":"local"}'
```

**Required arguments:**

- `--input` (json) — JSON object with kind, transport and scope strings; transport must be stdio or http and scope local, project or user

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## IDENTITY-DENIAL

### `memnoth identity-denial`

CLI-side identity-denial receipt checker over supplied evidence: grades a supplied principal by named deny rule; performs no authentication

**Examples:**

```bash
memnoth identity-denial '{"principal":{"db_role":"member","state":"active","grant_present":false}}'
```

**Required arguments:**

- `--input` (json) — JSON object with an optional principal object carrying db_role, state, grant_present and an optional claimed_roles array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## IMPORT

### `memnoth import supermemory probe`

Probe an external memory export: shapes and counts, nothing written

**Examples:**

```bash
memnoth import supermemory probe --from-file export.json
```

**Optional arguments:**

- `--from_file` (string) — External export JSON file to read (default: "")
- `--api_base` (string) — Base URL of the external API (probe only) (default: "")
- `--external_namespace` (string) — External namespace to read over the API (not the vault namespace) (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth import supermemory dry-run`

Preview an external memory import with a reconciled receipt; nothing written

**Examples:**

```bash
memnoth import supermemory dry-run --from-file export.json
```

**Optional arguments:**

- `--from_file` (string) — External export JSON file to read (default: "")
- `--api_base` (string) — Base URL of the external API (probe only) (default: "")
- `--external_namespace` (string) — External namespace to read over the API (not the vault namespace) (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth import supermemory apply`

Import an external memory export as review proposals in the vault

**Examples:**

```bash
memnoth import supermemory apply --from-file export.json
```

**Optional arguments:**

- `--from_file` (string) — External export JSON file to read (default: "")
- `--api_base` (string) — Base URL of the external API (probe only) (default: "")
- `--external_namespace` (string) — External namespace to read over the API (not the vault namespace) (default: "")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## IMPORT-ROUNDTRIP

### `memnoth import-roundtrip`

Import round-trip check over before/after id snapshot JSON: lost and added ids are named and the counts reconcile

**Examples:**

```bash
memnoth import-roundtrip --before '["rule-a","rule-b"]' --after '["rule-b","rule-a"]' --kind rules
```

**Optional arguments:**

- `--input` (json) — JSON object with before and after id snapshot arrays, plus an optional kind label
- `--before` (json) — Before snapshot as a JSON array of id strings or {id} objects; wins over input.before
- `--after` (json) — After snapshot as a JSON array of id strings or {id} objects; wins over input.after
- `--kind` (string) — Caller-supplied item kind label, echoed verbatim; wins over input.kind

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## INCIDENT-COMMANDER

### `memnoth incident-commander`

Incident write-approval wall over one JSON argument: a write is admitted only when its hash still binds and a named human approved it

**Examples:**

```bash
memnoth incident-commander '{"write":"revert a1b2c3d4","hash":"...","human_approved":true}'
```

**Required arguments:**

- `--input` (json) — JSON object: write and hash strings, plus human_approved boolean

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## INCOGNITO

### `memnoth incognito`

Run a named session whose passing leaves no trace

**Examples:**

```bash
memnoth incognito
```

**Optional arguments:**

- `--name` (string) — Name of the in-memory session
- `--strict` (bool) — Use the strict incognito preset (default: false)
- `--namespace` (string) — Vault namespace to probe (default: "default")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## INCOGNITO-REPORT

### `memnoth incognito-report`

Incognito zero-trace report over one JSON argument: probe surfaces in, receipt out

**Examples:**

```bash
memnoth incognito-report '{"surfaces":[["vault",0],["transcript",0]]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a surfaces array of [surface, residue] pairs or {surface, residue} objects; a bare array also works

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## INDEX-EXIT-RECEIPT

### `memnoth index-exit-receipt`

Exit-ramp dry run: a resolved index counts a bounded import plan, with no runtime import performed

**Examples:**

```bash
memnoth index-exit-receipt '{"index":{"tier":"resolved","symbols":["s1"],"edges":[]},"baseline_symbols":0}'
```

**Required arguments:**

- `--input` (json) — JSON object with an index object (tier, symbols, edges) and an optional baseline_symbols integer for comparison

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## INPUT-EDITING

### `memnoth input-editing`

Line input editing over text and op/ops JSON: word motions, kill word, yank and undo on one line buffer, applied in order with the kill buffer and history in the receipt

**Examples:**

```bash
memnoth input-editing '{"text":"hello world","op":"word_left"}'
```

**Required arguments:**

- `--input` (json) — JSON object with a text string, optional cursor and killed, and an op string or ops array; --text, --cursor, --killed, --op and --ops flags win

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## INSTALL-GATE

### `memnoth install-gate`

Install-onboarding gate over one artifacts JSON argument: every artifact must be signed; one unsigned name refuses the whole set and an empty set stays empty

**Examples:**

```bash
memnoth install-gate '{"artifacts":[{"name":"binary","signed":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an artifacts array of {name, signed} rows; a missing or malformed field is named on refusal

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## INTEGRATION-DIRECTORY

### `memnoth integration-directory`

Integration directory presence over one JSON argument: origin-tagged activations counted against all activations, untagged rows named

**Examples:**

```bash
memnoth integration-directory '{"listings":[{"name":"GitHub","origin":"github","activations":3}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a listings array of {name, origin, activations} objects; a missing or null array is an empty directory

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## INTEGRATIONS

### `memnoth integrations`

Connector importer dry run from connector and items JSON: offered partitions into imported, quarantined and skipped; an unsupported connector states NOT_SUPPORTED and imports nothing

**Examples:**

```bash
memnoth integrations '{"connector":{"name":"source-a","supported":true},"items":["alpha","beta"]}'
```

**Optional arguments:**

- `--input` (json) — JSON object: connector {name, supported} plus items array, or a connectors array for several connectors
- `--connector` (json) — Connector as JSON: a name string or a {name, supported} object
- `--items` (json) — Offered items as a JSON array of strings

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## JSONRPC-VALIDATE

### `memnoth jsonrpc-validate`

JSON-RPC pre-dispatch validation over one JSON argument: an id-less or unknown call is refused with a structured code instead of being dispatched

**Examples:**

```bash
memnoth jsonrpc-validate '{"method":"tools/call","id":1,"tool":"vault.search","known_tool":true}'
```

**Required arguments:**

- `--input` (json) — JSON object with method, has_id (or an id field), tool and known_tool; a refusal carries its JSON-RPC code and message

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## KEY-SOURCE

### `memnoth key-source`

Key-source precedence over one sources JSON argument: the first present source with a non-empty value is selected; presence without a value is refused by name

**Examples:**

```bash
memnoth key-source '{"sources":[{"name":"env","present":true,"value":"example"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a sources array of {name, present, value} rows in read order; value is a string or null

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## KEY-STACK

### `memnoth key-stack`

Keyboard stack over layers and key presses JSON: one press peels exactly one layer, and a press on an empty stack is the quit signal

**Examples:**

```bash
memnoth key-stack --layers '["session","palette","modal"]' --key esc
```

**Optional arguments:**

- `--input` (json) — JSON object with layers array plus a key string or a presses array
- `--layers` (json) — Starting layers as a JSON array of strings, bottom first; wins over input.layers
- `--key` (string) — One key press to apply: esc or ctrl_c; wins over input.key
- `--presses` (json) — Press sequence as a JSON array of key names, applied in order; wins over input.presses

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## KEYMAP

### `memnoth keymap`

View and remap key bindings

**Examples:**

```bash
memnoth keymap
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## KEYS

### `memnoth keys list`

List keys in this org, including revoked ones

**Examples:**

```bash
memnoth keys list
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth keys create`

Mint a key. The secret is printed once and never stored

**Examples:**

```bash
memnoth keys create --name ci --scope write
```

**Optional arguments:**

- `--name` (string) — A label so the key can be recognised later (default: "")
- `--scope` (enum) — The key's authority; the server decides the default (default: "read")
- `--project` (string) — Bind the key to one project id instead of the whole org (default: "")
- `--expires-in-days` (integer) — Stop working after this many days (server default: 90)
- `--never_expires` (bool) — Explicitly create a key with no deadline instead of the 90-day default (default: false)

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth keys revoke`

Revoke one key by id

**Examples:**

```bash
memnoth keys revoke key_123
```

**Required arguments:**

- `--id` (string) — Key id, as `mn keys list` reports it

**Optional arguments:**

- `--yes` (bool) — Answer yes without asking (default: false)
- `--dry_run` (bool) — Show what would be revoked without revoking anything (default: false)

**Overlay:** `Confirm` | **Danger:** `Destructive` | **Auth:** `Cloud`

---

### `memnoth keys revoke-all`

Revoke every live key in the org (owner or admin)

**Examples:**

```bash
memnoth keys revoke-all --yes
```

**Optional arguments:**

- `--yes` (bool) — Revoke every key without asking for confirmation (default: false)
- `--dry_run` (bool) — Count the live keys; revoke nothing (default: false)

**Overlay:** `Confirm` | **Danger:** `Destructive` | **Auth:** `Cloud`

---

## KG

### `memnoth kg index`

Build or update the code graph from the workspace

**Examples:**

```bash
memnoth kg index --full
```

```bash
memnoth kg index --no-embed
```

**Optional arguments:**

- `--full` (bool) — Discard the previous graph and rebuild from scratch (default: false)
- `--no_embed` (bool) — Structure only: skip embeddings (default: false)

**Overlay:** `Wizard` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth kg viz`

Index if needed, then open the code graph

Updates a missing or stale index locally, then opens the offline graph viewer. Browse symbols by source folder, search declarations, filter kinds, and inspect textual mention links. Available in the session as `/kg viz`.

**Examples:**

```bash
memnoth kg viz
```

```bash
memnoth kg viz --limit 3000
```

**Optional arguments:**

- `--limit` (integer) — Maximum symbols to draw (100–6000) (default: 1800)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth kg status`

What was built, when, and how stale it is

**Examples:**

```bash
memnoth kg status
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth kg impact`

What depends on a symbol: definitions, references, tests, blast radius

**Examples:**

```bash
memnoth kg impact PaymentRetrier --depth 3
```

**Required arguments:**

- `--symbol` (string) — Symbol name (e.g., PaymentRetrier, open_vault)

**Optional arguments:**

- `--depth` (integer) — How many hops of references to follow (default: 2)

**Overlay:** `Picker` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth kg search`

Find symbols by name

**Examples:**

```bash
memnoth kg search open_vault --limit 50
```

**Required arguments:**

- `--query` (string) — Name fragment

**Optional arguments:**

- `--limit` (integer) — Maximum symbols (default: 20)

**Overlay:** `Picker` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth kg semdiff`

Structural diff between two git revisions: symbols added, removed or changed

Snapshots two git revisions (a branch, tag, or sha) by indexing each from a temporary worktree, then reports the symbols added, removed or changed between them, with how each symbol's mentions moved. Changed means the stored declaration shape differs (kind, exported, or position). Uncommitted changes are in neither snapshot.

**Examples:**

```bash
memnoth kg semdiff main HEAD
```

```bash
memnoth kg semdiff v1.0 v1.1
```

**Required arguments:**

- `--base` (string) — Base revision: a branch, tag, or sha
- `--head` (string) — Head revision: a branch, tag, or sha

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## LABOR-MARKETPLACE

### `memnoth labor-marketplace`

Agent labor-marketplace escrow settlement over one listing JSON: a delivered, undisputed listing pays out; disputed or undelivered escrow is held, and a zero-funded listing is refused by name

**Examples:**

```bash
memnoth labor-marketplace '{"id":"job-1","escrow_micros":1000,"delivered":true,"disputed":false}'
```

**Required arguments:**

- `--input` (json) — JSON object with id (or listing_id) and escrow_micros, flat or under listing, plus boolean delivered and disputed flags

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## LEAF-PARITY

### `memnoth leaf-parity`

Leaf parity over one JSON argument: every clap leaf must have a registry row and every registry row must name a leaf clap parses; both directions are named

**Examples:**

```bash
memnoth leaf-parity '{"leaves":["kg status"],"rows":["kg status"]}'
```

**Optional arguments:**

- `--input` (json) — JSON object with leaves and rows arrays of leaf paths
- `--leaves` (json) — Clap leaf paths as a JSON array of strings; wins over input.leaves
- `--rows` (json) — Registry row paths as a JSON array of strings; wins over input.rows

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## LEGAL-BRAND-OPS

### `memnoth legal-brand-ops`

Legal and brand review cadence over one JSON argument: assets plus now_ms, overdue assets named, an empty calendar never ready

**Examples:**

```bash
memnoth legal-brand-ops '{"assets":[{"name":"guideline","review_due_ms":1000,"reviewed_at_ms":0}],"now_ms":2000}'
```

**Required arguments:**

- `--input` (json) — JSON object: assets array of {name, review_due_ms, reviewed_at_ms} plus a required now_ms integer

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## LINEAGE-TIMELINE

### `memnoth lineage-timeline`

Decision lineage timeline over one decisions JSON argument: outcomes close decisions and a named reopen reopens a decision, counted in a receipt

**Examples:**

```bash
memnoth lineage-timeline '{"decisions":[{"id":"d1","at_ms":1,"outcome":"done"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a decisions array of {id, at_ms, outcome, reopened} rows and an optional reopen_id to reopen one decision

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## LIVE-HOST-SMOKE

### `memnoth live-host-smoke`

Live-host smoke gate over env JSON: a live run is permitted only when the named gate variable is set; a skipped receipt never reads as a pass, and an unmeasured guard is never satisfied

**Examples:**

```bash
memnoth live-host-smoke '{"env":{"MN_HOST_SMOKE":"1"}}'
```

**Required arguments:**

- `--input` (json) — JSON object with an env object (or [name, value] pairs) and optional before_hash/after_hash strings; exactly one hash is an error

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## LOCAL-MCP-SCAN

### `memnoth local-mcp-scan`

Score a local MCP fleet from one JSON argument: names, schema_bytes and canary; offline, deterministic, an unobserved canary is never clean

**Examples:**

```bash
memnoth local-mcp-scan '{"names":["mem_search"],"schema_bytes":512}'
```

**Required arguments:**

- `--input` (json) — Scan JSON object with optional names array, schema_bytes (one integer or a name-to-count map) and canary {target, launches, findings}

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## LOGS-PIPELINE

### `memnoth logs-pipeline`

Logs pipeline over lines JSON: one redacting pipeline in order — shaped secrets replaced, absolute paths relativized, clean lines unchanged

**Examples:**

```bash
memnoth logs-pipeline '{"lines":["token=abcdefgh12345678 ready"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a lines array of strings (a line or text string, a bare array, or a bare string are also accepted)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## LSP-TOOLS

### `memnoth lsp-tools`

LSP tools over method, term and rows JSON: diagnostics are the error rows only, references match a term, definition is the first exact-name hit or an honest none

**Examples:**

```bash
memnoth lsp-tools '{"method":"diagnostics","rows":["error: one","ok"]}'
```

**Optional arguments:**

- `--input` (json) — JSON object with method, optional term, and rows and/or symbols; explicit flags win
- `--method` (string) — Method name: diagnostics, references or definition; wins over input.method
- `--term` (string) — Term to match; wins over input.term
- `--rows` (json) — Rows as a JSON array of strings; wins over input.rows
- `--symbols` (json) — Symbols as a JSON array; wins over input.symbols

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## MARKET-MAKER

### `memnoth market-maker`

Decide MCP market maker viability from an external pack set

Counts the external packs in the JSON argument and returns a receipt: ten or more packs are live, fewer are killed with the named reason insufficient_external_packs. Weights never change the decision. Writes nothing.

**Examples:**

```bash
memnoth market-maker '{"packs":[["external/a",1],["external/b",2]]}'
```

**Optional arguments:**

- `--input` (json) — JSON with a packs array of [name, weight] pairs or {name, weight} objects (default: {})

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## MCP

### `memnoth mcp serve`

Serve the graph over MCP (stdio by default, HTTP with --http)

**Examples:**

```bash
memnoth mcp serve --http --profile code
```

**Optional arguments:**

- `--http` (bool) — Serve over loopback HTTP instead of stdio (default: false)
- `--db` (string) — Vault to serve. Defaults to this CLI's resolved vault (default: "")
- `--profile` (enum) — Tool profile: micro, memory, coord, code, full, agent (default: "full")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp doctor`

What is registered, and where — profile, tool counts, client configs

**Examples:**

```bash
memnoth mcp doctor
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp add`

Write a client's MCP config for this server

**Examples:**

```bash
memnoth mcp add --local --clients claude,cursor,codex
```

```bash
memnoth mcp add --clients claude,cursor,codex --profile code
```

**Required arguments:**

- `--clients` (array) — Clients to write: claude, cursor, codex, zed, opencode. Comma-separated.

**Optional arguments:**

- `--profile` (enum) — Tool profile to register. Defaults to memory for --local, full otherwise. (default: "")
- `--url` (string) — Server endpoint. Defaults to the configured URL (default: "")
- `--token` (string) — Bearer token for the client's header. Defaults to $MEMNOTH_MCP_TOKEN. Never written to memnoth's own config. (default: "")
- `--token_env` (string) — Name of an env var the host should read the token from, for hosts with documented indirection (Codex); avoids writing the token into the client config (default: "")
- `--local` (bool) — Register a local stdio server against this vault instead of the cloud endpoint (default: false)
- `--team` (string) — Team vault to register a shared team vault path instead of the personal vault; requires --local (default: "")
- `--db` (string) — Vault path for local registration. Defaults to the configured vault (default: "")
- `--allow_writes` (bool) — Allow a local server to write beliefs; read-only otherwise (default: false)
- `--dry_run` (bool) — Show what would be written without touching a file (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth mcp call`

Call one MCP tool without a transport in front of it

**Examples:**

```bash
memnoth mcp call kg_status --args '{}'
```

**Required arguments:**

- `--tool` (string) — Tool name (e.g., kg_status, vault_asof)

**Optional arguments:**

- `--args` (json) — Arguments as a JSON object. Defaults to {{}} (default: {})
- `--profile` (string) — Profile that gates the call (default: "")
- `--allow_writes` (bool) — Allow a mutating tool against a read-only registration (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Session`

---

### `memnoth mcp selftest`

Run the server's own initialize/tools/list/resources/list probe

**Examples:**

```bash
memnoth mcp selftest
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp manifest`

Print the machine-readable host manifest (one row per supported agent)

**Examples:**

```bash
memnoth mcp manifest --compact
```

**Optional arguments:**

- `--compact` (bool) — Emit compact JSON (default is pretty) (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp remove`

Remove a client's MCP registration

**Examples:**

```bash
memnoth mcp remove --clients cursor --token
```

**Required arguments:**

- `--clients` (array) — Clients to remove: claude, cursor, codex, zed, opencode, vscode. Comma-separated, or repeat the flag. Omit to remove from every detected client.

**Optional arguments:**

- `--token` (bool) — Also remove the token from the client's config (default: false)
- `--dry_run` (bool) — Show what would be removed without touching a file (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth mcp list`

List all registered MCP clients

**Aliases:** `clients`

**Examples:**

```bash
memnoth mcp list
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp activity`

Show local MCP tool calls recorded by this machine's servers

**Examples:**

```bash
memnoth mcp activity
```

**Optional arguments:**

- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp sync`

Sync local MCP daily call counts to the cloud

**Examples:**

```bash
memnoth mcp sync
```

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth mcp apply`

Apply MCP changes queued from the web MCP page to this device

**Examples:**

```bash
memnoth mcp apply
```

**Optional arguments:**

- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `Cloud`

---

### `memnoth mcp connect`

Pair this computer with your account and keep it in sync in the background

Accepts a pairing code or memnoth://connect?code=... link, signs in when needed, registers this computer, uploads its first context snapshot, and starts the background companion that applies web-queued changes and refreshes presence and usage.

**Examples:**

```bash
memnoth mcp connect ABC123
```

```bash
memnoth mcp connect 'memnoth://connect?code=ABC123'
```

**Optional arguments:**

- `--code` (string) — Pairing code or memnoth://connect?code=... link from the web (default: "")
- `--name` (string) — Friendly name shown on the web (defaults to this computer's OS) (default: "")
- `--project` (string) — Project this computer reports to (defaults to this workspace's project) (default: "")
- `--foreground` (bool) — Run the companion watcher in this process instead of in the background (does not write a background PID) (default: false)
- `--interval` (integer) — Seconds between polls for web-queued changes (default: 5)
- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth mcp disconnect`

Stop the background companion and unpair this computer

**Examples:**

```bash
memnoth mcp disconnect
```

**Optional arguments:**

- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth mcp watch`

Keep applying web-queued MCP changes as they arrive (Ctrl+C stops)

**Examples:**

```bash
memnoth mcp watch --interval 5
```

**Optional arguments:**

- `--interval` (integer) — Seconds between polls (default: 5)
- `--snapshot_every` (integer) — Seconds between automatic context snapshot uploads (default: 60)
- `--quiet` (bool) — Suppress stdout and log errors to mcp/companion.log (background mode) (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `Cloud`

---

### `memnoth mcp test`

Run tools/list and a real call to verify the server works

**Examples:**

```bash
memnoth mcp test
```

```bash
memnoth mcp test --clients cursor --upload
```

**Required arguments:**

- `--clients` (array) — Verify the registered local config of these host clients instead of the CLI self-check: claude, cursor, codex, zed, opencode, vscode, gemini. Cannot be combined with --profile or --allow-writes.

**Optional arguments:**

- `--tool` (string) — Tool to call for the real test (default: a no-argument read-only status tool the profile advertises) (default: "")
- `--allow_writes` (bool) — Allow a mutating probe tool against a read-only registration (default: false)
- `--profile` (string) — Profile to use for the test (default: "")
- `--upload` (bool) — Upload the result as a connection receipt after the local probe (requires sign-in) (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp token`

Mint an MCP bearer token from the cloud for this account

**Examples:**

```bash
memnoth mcp token
```

**Optional arguments:**

- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth mcp logs`

Show MCP server logs (agent events, lifecycle)

**Examples:**

```bash
memnoth mcp logs --tail 50
```

**Optional arguments:**

- `--session` (string) — Session to show logs for (default: all sessions) (default: "")
- `--tail` (integer) — Number of events to show from the end (default: 50)
- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp profile show`

Show the current active MCP profile

**Examples:**

```bash
memnoth mcp profile show
```

**Optional arguments:**

- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp profile set`

Set the active MCP profile

**Examples:**

```bash
memnoth mcp profile set code
```

**Required arguments:**

- `--profile` (enum) — Profile name

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth mcp exposes`

Show what tools each profile advertises

**Examples:**

```bash
memnoth mcp exposes
```

**Optional arguments:**

- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp restart`

Restart the MCP server

**Examples:**

```bash
memnoth mcp restart
```

**Optional arguments:**

- `--server` (string) — Server name (for HTTP servers) (default: "")
- `--force` (bool) — Force restart even if not running (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## MCP-AUDIENCE

### `memnoth mcp-audience`

CLI-side MCP-audience receipt checker over supplied evidence: grades supplied mode and scope against a target surface by named rule; verifies no token

**Examples:**

```bash
memnoth mcp-audience '{"credential":{"mode":"rs256_session","scopes":["mcp:read"]},"surface":"cloud_api"}'
```

**Required arguments:**

- `--input` (json) — JSON object with a credential object (mode, scopes) and a surface string; the mint surface also needs requested_scope and approver_scope

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## MCP-DIAGNOSTICS

### `memnoth mcp-diagnostics`

Redacted MCP host-launch diagnostics bundle over one JSON argument: the last 20 tail lines shaped-redacted, env key names only, failing steps keep the bundle not ok

**Examples:**

```bash
memnoth mcp-diagnostics '{"steps":[{"step":"spawn","ok":true}],"tail":["server ready"],"env_keys":["PATH"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with optional steps, tail/lines and env_keys/env; env values are never read into the receipt

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## MCP-FIREWALL

### `memnoth mcp-firewall`

MCP firewall over one JSON argument: admit or refuse one tool call by tool, class and policy; deny wins, absent policy denies

**Examples:**

```bash
memnoth mcp-firewall '{"tool":"get_issue","class":"read","policy":[["tool:get_issue",true]]}'
```

**Required arguments:**

- `--input` (json) — JSON object: tool and class strings, policy array of [key, allowed] rules, optional pivot boolean

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## MCPS-FRAME

### `memnoth mcps-frame`

MCP picker first frame over one JSON argument: checkbox state is shown before any probe, and only checked hosts become write targets; an empty set names the absence

**Examples:**

```bash
memnoth mcps-frame '{"rows":[{"host":"local","checked":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an optional rows array of {host, checked, probed} objects

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## MEETING-TO-MEMORY

### `memnoth meeting-to-memory`

Meeting-to-memory over one records JSON argument: a fixture meets the gate only when speaker misattribution is at or below the ceiling and reviewer acceptance at or above the floor

**Examples:**

```bash
memnoth meeting-to-memory '{"records":[{"attributed":"a","actual":"a","accepted":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a records array of {attributed, actual, accepted} rows; the two speakers are non-blank strings and accepted is a boolean

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## MEMORY

### `memnoth lineage`

Trace source to belief to decision to code, every edge dated

**Aliases:** `vault.explain`

**Examples:**

```bash
memnoth lineage rate_limit
```

**Required arguments:**

- `--entity` (string) — Entity whose provenance to trace

**Optional arguments:**

- `--depth` (string) — How many relation hops to follow (default: "3")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth why`

Why this code is like this: belief, code, and supersession chain

**Examples:**

```bash
memnoth why rate_limit
```

```bash
memnoth why rate_limit --at 2026-09-01
```

**Required arguments:**

- `--symbol` (string) — Symbol to explain

**Optional arguments:**

- `--at` (string) — Read the vault as it stood at WHEN (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth evidence`

Compose belief, author, approval, commit and impact for one subject

Five read-only pages over the existing why, lineage, receipt and impact backends. Every link states whether it was measured, partial, not_recorded or stale. Nothing is upgraded to a receipt on the strength of a session-only approval.

**Examples:**

```bash
memnoth evidence rate_limit
```

**Required arguments:**

- `--subject` (string) — Symbol or entity whose evidence chain to compose

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

## MEMORY-API-PILOTS

### `memnoth memory-api-pilots`

Memory API pilot verdict over one JSON argument: volume and duration must both hold for the same pilot

**Examples:**

```bash
memnoth memory-api-pilots '{"pilots":[{"harness":"h1","calls_per_week":12000,"days":90}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a pilots array of {harness, calls_per_week, days} rows, or a bare array of the same

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## MEMORY-COMPILE

### `memnoth memory-compile`

Memory compiler over one slots/budget JSON argument: retarget diff of added and removed names, with a verified diet fallback when a required slot does not fit

**Examples:**

```bash
memnoth memory-compile '{"slots":[{"name":"core","weight":2,"required":true}],"budget":4,"verify":true}'
```

**Required arguments:**

- `--input` (json) — JSON object with a slots array of {name, weight, required} rows and a budget, plus optional previous names and a verify flag

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## MEMORY-DIVIDENDS

### `memnoth memory-dividends`

Team memory dividends over one JSON argument: a dividend is earned only when a deposit later changed behaviour, and raw counts travel with the rate

**Examples:**

```bash
memnoth memory-dividends '{"contributors":[{"contributor":"Ada","receipts":3,"behaviour_changes":2}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a contributors array of {contributor, receipts, behaviour_changes} rows, or a bare array of the same

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## MEMORY-FORENSICS

### `memnoth memory-forensics`

Memory forensics replay over one ops/expected JSON argument: replay an ordered fact log, require exact re-derivation of the clean fixture and closed redaction

**Examples:**

```bash
memnoth memory-forensics '{"ops":[{"op":"set","key":"a","value":"b"}],"expected":{"a":"b"}}'
```

**Required arguments:**

- `--input` (json) — JSON object with an ops array of {op, key, value} rows and an expected object of key/value strings

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## MERGE

### `memnoth merge`

Merge a child branch, surfacing belief conflicts

**Examples:**

```bash
memnoth merge <branch>
```

**Required arguments:**

- `--branch` (string) — The branch to merge in

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## METERING-LIABILITY

### `memnoth metering-liability`

Credits ledger liability fold over one JSON argument: replay is inert, a void restores only its named spend and liability never goes negative

**Examples:**

```bash
memnoth metering-liability '{"granted":10,"allocations":[{"ref_id":"call-1","amount":4,"state":"committed"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a granted signed integer and an allocations array of {ref_id, amount, state} rows (committed or voided)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## METRICS-PROGRAMME

### `memnoth metrics-programme`

Metrics programme payback over one cohort JSON argument: the payback multiple comes from the cohort's own totals only, and an empty cohort or a zero acquisition denominator is refused with a null multiple, never a borrowed rate

**Examples:**

```bash
memnoth metrics-programme '{"cac_micros":1000,"ltv_micros":3000,"customers":2}'
```

**Required arguments:**

- `--input` (json) — JSON object with cac_micros, ltv_micros and customers integers

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## MIGRATION-PROVENANCE

### `memnoth migration-provenance`

Migration provenance over records JSON: records with an id and origin are carried forward verbatim in input order, a missing field is named as dropped, and the receipt reconciles offered = preserved + dropped

**Examples:**

```bash
memnoth migration-provenance '{"records":[{"id":"r1","origin":"vault","at_ms":1}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a records array of {id, origin, at_ms} rows

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## MISSION-BOARD

### `memnoth mission-board`

Mission board over items JSON: work items partitioned into running, queued and needs-you lanes; an item needing a human is always in needs-you, and the lane counts reconcile to the total

**Examples:**

```bash
memnoth mission-board '{"items":[{"id":"w1","state":"running","needs_human":true},{"id":"w2","state":"queued","needs_human":false}]}'
```

**Required arguments:**

- `--input` (json) — Items JSON: an array of {id, state, needs_human} objects, or an object with an items array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## MODEL-STAMP

### `memnoth model-stamp`

Model stamp over stamped/current JSON: an exact model and price-pair match passes; any drifted field is named in the receipt with a restamp required, and an unstamped model switch never passes

**Examples:**

```bash
memnoth model-stamp '{"stamped":{"model":"model-a","input_micros":0,"output_micros":0},"current":{"model":"model-a","input_micros":0,"output_micros":0}}'
```

**Required arguments:**

- `--input` (json) — JSON object with stamped and current objects, each {model, input_micros, output_micros}

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## MONEY-LEAK-RECEIPT

### `memnoth money-leak-receipt`

CLI-side money-leak receipt checker over supplied evidence: grades caller-supplied ledger events by idempotency and floor; grants no balance and debits no wallet; not cloud enforcement and not proof a gate passed

**Examples:**

```bash
memnoth money-leak-receipt '{"events":[{"kind":"activate","key":"period-1","payment_id":"pay-1"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with applied_period_keys and applied_event_refs string arrays and an events array of {kind, key} rows with optional payment_id, welcome flags, amount fields and state

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## NESTED-INSTRUCTIONS

### `memnoth nested-instructions`

Nested instruction chain over one docs JSON argument: documents ordered root first, nearer key=value lines win per key with provenance named, and the retained body is capped with truncation reported by name

**Examples:**

```bash
memnoth nested-instructions '{"docs":[{"path":"AGENTS.md","body":"mode=base"},{"path":"src/AGENTS.md","body":"mode=near"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a docs array of {path, body} entries (or [path, body] pairs), plus optional cap_bytes

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## NEURAL-SYMBOLIC

### `memnoth neural-symbolic`

Neural-symbolic promotion core over one JSON argument: only a verified edge is promoted; an unverified score alone is blocked with its reason

**Examples:**

```bash
memnoth neural-symbolic '{"edges":[{"from":"a","to":"b","score":0.9,"verified":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an edges array of {from, to, score, verified} rows

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## NEURAL-SYMBOLIC-PROMOTION

### `memnoth neural-symbolic-promotion`

Neural-symbolic promotion gate over one claims JSON argument: a claim is promoted only on a named verifier's PROVEN verdict at that verifier's tier, never on its score; conflicting verdicts abstain

**Examples:**

```bash
memnoth neural-symbolic-promotion '{"claims":[{"claim_id":"c1","score":0.9,"verdicts":[{"verifier":"v1","verdict":"PROVEN","tier":"T2","resolution":"settled"}]}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a claims array of {claim_id, score, tombstoned, verdicts} rows; each verdict names a verifier, verdict (PROVEN, REFUTED or ABSTAIN), tier and resolution

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## NO-TOKEN-TAX

### `memnoth no-token-tax`

No-token-tax receipt over one JSON argument: the offer partitions into served, blocked and skipped, tax zero

**Examples:**

```bash
memnoth no-token-tax '{"offered":8,"served":3,"blocked":2,"skipped":3}'
```

**Required arguments:**

- `--input` (json) — JSON object with offered, served, blocked and skipped counts, nested under offer or flat

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## OAUTH-GRANT-CORE

### `memnoth oauth-grant-core`

Receipt one OAuth grant custody action (digest-only)

Enrol, refresh, step_up or inspect one grant. Only a digest is held; refresh replaces it and increments a count, step_up raises a flag, and no secret is accepted, emitted or persisted by this core. Writes nothing.

**Examples:**

```bash
memnoth oauth-grant-core '{"action":"inspect"}'
```

**Optional arguments:**

- `--input` (json) — JSON object with an action, digest-only id/hash and caller-held state (default: {})

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## OBSERVABILITY

### `memnoth observability`

SLO error-budget receipt from counts JSON: error rate over the supplied total, budget remaining, and an explicit rate-limit pair stated as given; no denominator means unknown, never invented

**Examples:**

```bash
memnoth observability --total 1000 --failures 5
```

**Optional arguments:**

- `--input` (json) — Counts JSON object: total, failures, optional slo_target_error_rate, and requests together with rate_limit
- `--total` (integer) — Total requests counted over; absent means unknown denominator
- `--failures` (integer) — Requests that failed
- `--requests` (integer) — Requests in the rate-limit window; given with rate-limit only
- `--rate_limit` (integer) — Maximum requests allowed in the window; given with requests only

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## OFFBOARDING-CAPSULE

### `memnoth offboarding-capsule`

Offboarding capsule over one JSON argument: a seal names its owner and items, and a revival restores only for the matching reviver

**Examples:**

```bash
memnoth offboarding-capsule '{"op":"seal","owner":"alice","items":["doc"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an op of seal (owner and items string array) or revive (reviver and a capsule object)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## OMP-CONFIG

### `memnoth omp-config`

Emit direct-JSON config for one stdio server from server and argv JSON: explicit stdio type, env references only, a literal env value is refused by key name

**Examples:**

```bash
memnoth omp-config '{"server":"memnoth","argv":["memnoth-mcp","serve"],"env_refs":["MEMNOTH_TOKEN={env:MEMNOTH_TOKEN}"]}'
```

**Optional arguments:**

- `--input` (json) — JSON object with server, argv and optional env_refs
- `--server` (string) — Server name; wins over input.server
- `--argv` (json) — Command and arguments as a JSON array of strings; wins over input.argv
- `--env_refs` (json) — Env references as a JSON array of strings; wins over input.env_refs

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ONBOARDING

### `memnoth onboarding`

Replayable first-run onboarding card

**Examples:**

```bash
memnoth onboarding
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ONBOARDING-LADDER

### `memnoth onboarding-ladder`

Onboarding mission ladder over one missions JSON argument: a day-1 PR receipt is minted only when every supplied mission is done and force is refused

**Examples:**

```bash
memnoth onboarding-ladder '{"missions":[{"id":"m1","done":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a missions array of {id, done} objects, or a bare array of the same rows; force is always refused

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ONBOARDING-PROVED

### `memnoth onboarding-proved`

Report onboarding steps as proved state: written is not verified

**Examples:**

```bash
memnoth onboarding-proved '[{"name":"auth","verified":true}]'
```

**Required arguments:**

- `--steps` (json) — Steps JSON array of {name, verified} objects, or an object with a steps array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## OPS-ROTA

### `memnoth ops-rota`

Ops-rota readiness over one JSON argument: runbooks plus now_ms, stale and never-exercised runbooks are named gaps

**Examples:**

```bash
memnoth ops-rota '{"runbooks":[{"id":"checkout-outage","exercised_at_ms":1000,"steps":12}],"now_ms":2000}'
```

**Required arguments:**

- `--input` (json) — JSON object: runbooks array of {id, exercised_at_ms, steps} plus a required now_ms integer

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ORG

### `memnoth org show`

Show the org: name, plan, your role, and its counts

**Examples:**

```bash
memnoth org show
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth org rename`

Rename the org (owner or admin)

**Examples:**

```bash
memnoth org rename Astrivya
```

**Required arguments:**

- `--name` (string) — The new display name

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth org members`

List the org's members

**Examples:**

```bash
memnoth org members
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth org add-member`

Add an existing account to the org by email

**Examples:**

```bash
memnoth org add-member dev@example.com --role admin
```

**Required arguments:**

- `--email` (string) — The address of an account that already exists

**Optional arguments:**

- `--role` (enum) — Role to grant: owner, admin or member (default: "member")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth org set-role`

Change a member's role: owner, admin or member

**Examples:**

```bash
memnoth org set-role usr_1 admin
```

**Required arguments:**

- `--user-id` (string) — The member's user id, as `mn org members` reports it
- `--role` (enum) — The new role: owner, admin or member

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth org remove-member`

Remove a member, their project grants and their keys

**Examples:**

```bash
memnoth org remove-member usr_1
```

**Required arguments:**

- `--user-id` (string) — The member's user id

**Overlay:** `Confirm` | **Danger:** `Destructive` | **Auth:** `Cloud`

---

### `memnoth org invites`

List pending invites

**Examples:**

```bash
memnoth org invites
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth org invite`

Invite someone by email; the link and code are shown once

**Examples:**

```bash
memnoth org invite new@example.com
```

**Required arguments:**

- `--email` (string) — The invitee's email address

**Optional arguments:**

- `--role` (enum) — Role the invite carries: admin or member (default: "member")
- `--project` (string) — Guest invite only: the one project it reaches (requires --access-level) (default: "")
- `--access_level` (string) — Guest invite only: level on that project (viewer, developer or admin) (default: "")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth org withdraw`

Withdraw a pending invite

**Examples:**

```bash
memnoth org withdraw inv_1
```

**Required arguments:**

- `--id` (string) — Invite id, as `mn org invites` reports it

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth org audit`

Show the org audit log (owner or admin)

**Examples:**

```bash
memnoth org audit --limit 50
```

**Optional arguments:**

- `--limit` (string) — Maximum entries to return (server clamps to 1-500) (default: "")
- `--action` (string) — Only entries whose action matches exactly, e.g. project.created (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth org orgs`

List the organizations this credential belongs to

**Examples:**

```bash
memnoth org orgs
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth org switch-org`

Switch the active organization, by slug as `mn org orgs` reports it

**Examples:**

```bash
memnoth org switch-org astrivya
```

**Required arguments:**

- `--slug` (string) — Organization slug, as `mn org orgs` reports it

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

## ORG-BRAIN-ANSWERS

### `memnoth org-brain-answers`

Org-brain cited answers over question/sources JSON: only a matching source with a citation id may become a claim; an uncited or unmatched source is trimmed, never copied into the answer

**Examples:**

```bash
memnoth org-brain-answers '{"question":"reset policy","sources":[{"id":"s1","text":"reset needs approval"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a question string and a sources array of {id, text} objects; a blank question is refused

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ORG-HIERARCHY

### `memnoth org-hierarchy`

Resolve one setting across org, team and project scopes: narrower wins

**Examples:**

```bash
memnoth org-hierarchy --scopes '["org:share=allow","team:share=deny"]' --key share
```

**Required arguments:**

- `--scopes` (json) — JSON array of scope declarations, widest first: <scope>:<key>=<allow|deny>
- `--key` (string) — The setting key to resolve

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ORIGIN-VALIDATION

### `memnoth origin-validation`

Origin validation over one JSON argument: the origin must equal one allowed entry byte for byte; missing or foreign is refused by name in the receipt

**Examples:**

```bash
memnoth origin-validation '{"origin":"http://127.0.0.1:8788","allowed":["http://127.0.0.1:8788"]}'
```

**Required arguments:**

- `--input` (json) — JSON object: origin string (or null/missing) and optional allowed array of exact origin strings; absent allowed means the default loopback origins

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ORPHAN-REAPER

### `memnoth orphan-reaper`

Orphan reaper over procs/live_hosts JSON: names the pids to tree-kill — alive processes whose owner host is not among the live hosts; a live-host or dead process is never named

**Examples:**

```bash
memnoth orphan-reaper '{"procs":[{"pid":100,"owner_host":"host-a","alive":true}],"live_hosts":["host-b"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a procs array of {pid, owner_host, alive} rows and a live_hosts array of host names

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## OSS-BOUNDARY

### `memnoth oss-boundary`

Open-core boundary scan over lines plus forbidden JSON: violations are reported by line number only, never line text or matched token, and an empty scan is not a pass

**Examples:**

```bash
memnoth oss-boundary '{"lines":["clean line","bad token here"],"forbidden":["bad token"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with lines and forbidden string arrays; explicit --lines/--forbidden win

**Optional arguments:**

- `--lines` (json) — Lines to scan as a JSON array of strings (default: {})
- `--forbidden` (json) — Forbidden boundary tokens as a JSON array of strings (default: {})

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## OUTCOME-SETTLEMENTS

### `memnoth outcome-settlements`

Outcome-based settlement gate over one JSON argument: live only on a voluntary settlement at or below the caller's dispute-rate bar

**Examples:**

```bash
memnoth outcome-settlements '{"bar_permille":100,"settlements":[{"reference":"s1","settled":true,"disputed":false}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a caller-supplied bar_permille and a settlements array of {reference, settled, disputed} rows

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## OVERNIGHT-SHIFTS

### `memnoth overnight-shifts`

Decide an overnight shift from its morning brief JSON

One JSON object: action shift (optional brief; no brief means no action) or action merge (a src string; always refused, because there are zero overnight merges). Writes nothing.

**Examples:**

```bash
memnoth overnight-shifts '{"action":"shift","brief":"shelf candidate patches for morning review"}'
```

**Required arguments:**

- `--input` (json) — JSON object with action (shift or merge) plus brief or src

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## OWNERSHIP-INFERENCE

### `memnoth ownership-inference`

Ownership inference from explicit attestations only: a path carrying |owner=<name> names that owner, every other path abstains and is listed unattested; nothing is guessed

**Examples:**

```bash
memnoth ownership-inference --paths '{"paths":["src/payments/refund.rs|owner=alice","src/payments/mod.rs"]}'
```

**Required arguments:**

- `--paths` (json) — JSON object with a paths array of strings (or the bare array); each string may carry an |owner=<name> attestation

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PACK-CLOSINGS

### `memnoth pack-closings`

Evidence-pack pilot-closing gate over pilots JSON: the gate is live only when two distinct pilots closed using the pack; a kill names the gap

**Examples:**

```bash
memnoth pack-closings '{"pilots":[{"id":"p1","closed_using_pack":true},{"id":"p2","closed_using_pack":true}]}'
```

**Required arguments:**

- `--input` (json) — An array of {id, closed_using_pack} rows, or an object with a pilots array; two distinct non-blank closures are required

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PACK-PASSPORT

### `memnoth pack-passport`

Run the pack passport exit drill over one JSON argument

Reads a pack passport {pack, grants} and an optional cancelled flag, then returns the exit-drill receipt: every issued grant is named as surviving or revoked, with counts that always close.

**Examples:**

```bash
memnoth pack-passport '{"pack":"release","grants":["rules.core"],"cancelled":true}'
```

**Required arguments:**

- `--passport` (json) — Passport JSON: nested under passport or flat, plus optional cancelled flag

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PAGINATION-FOLLOWER

### `memnoth pagination-follower`

Bounded cursor-pagination follower over one JSON argument: repeated and non-string cursors stop the walk and are named, budgets always bound it

**Examples:**

```bash
memnoth pagination-follower '{"pages":[{"cursor":null,"items":["a"],"next":null}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a pages array of {cursor, items, next} rows and optional budgets of max_pages, max_items, max_bytes and max_time_ms

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PAID-WINDOW-RECEIPT

### `memnoth paid-window-receipt`

CLI-side paid-window receipt checker over supplied evidence: grades one caller-supplied mandate and action against the paid-window rule; freezes unpaid writes and floors seats in the receipt; moves no money, not cloud enforcement and not proof a gate passed

**Examples:**

```bash
memnoth paid-window-receipt '{"mandate":{"status":"active","window_open":true,"date_present":true},"action":"write"}'
```

**Required arguments:**

- `--input` (json) — JSON object with a mandate object (status, window_open, date_present) and an action string (read, write, sync_bytes or seat), plus seats_claimed and free_seat_floor for a seat action

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PALETTE-HONESTY

### `memnoth palette-honesty`

Palette honesty over one JSON argument: every command the palette offers must have a runnable counterpart; an unrunable offer is named

**Examples:**

```bash
memnoth palette-honesty '{"offered":["alpha"],"runnable":["alpha"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with offered and runnable arrays of command names; every offered name must have a runnable counterpart

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PARCEL-SHIPPING

### `memnoth parcel-shipping`

Parcel shipping over one JSON argument: build a content-hashed manifest from paths rows, or verify one parcel against its content; a mismatch is stated, not dropped

**Examples:**

```bash
memnoth parcel-shipping '{"paths":[["shard-a","hello world"]]}'
```

**Required arguments:**

- `--input` (json) — JSON object: {paths: [[shard, content], ...]} to build, or {verify: {id, shard, hash, content}} to verify

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PARTNER-FEDERATION-CORE

### `memnoth partner-federation-core`

Partner-federated memory over one events/certs JSON argument: replay bilateral sign/revoke into an effective grant state, requiring a disclosure certificate for every sign

**Examples:**

```bash
memnoth partner-federation-core '{"events":[{"partner":"acme","action":"sign"}],"certs":{"acme":"cert-1"}}'
```

**Required arguments:**

- `--input` (json) — JSON object with an events array of {partner, action} rows and an optional certs object mapping partners to disclosure certificate ids

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PERFORMANCE-LEAGUES

### `memnoth performance-leagues`

Agent performance-league admission over entrants JSON: at least three entrants and a present report hash is live, anything else is killed with its reason named in the receipt

**Examples:**

```bash
memnoth performance-leagues '{"entrants":3,"report_hash":"abc"}'
```

**Required arguments:**

- `--input` (json) — JSON object with an entrants unsigned-integer count and a report_hash string, or an entries array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PERMISSION-CLASS

### `memnoth permission-class`

Permission classification over tool or rows JSON: one table classifies every tool, unknown tools fail closed to write, and a screen label that disagrees is flagged by name

**Examples:**

```bash
memnoth permission-class '{"tool":"read_file"}'
```

**Required arguments:**

- `--input` (json) — JSON object with a tool string (optionally a label), or a rows array of [tool, label] pairs

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PERMISSION-RETRIEVAL

### `memnoth permission-retrieval`

Permission-aware retrieval over one JSON argument: allowed owners' docs reach hits and embeddings, denied docs are counted only in excluded_count and named nowhere

**Examples:**

```bash
memnoth permission-retrieval '{"docs":[{"id":"doc-a","owner":"alice","embedding":[0.1,0.2]}],"allowed_owners":["alice"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a docs array of {id, owner, embedding} objects and an allowed_owners array of owner strings; an omitted allowlist allows nobody

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PERMISSIONS-DRILL

### `memnoth permissions-drill`

MCP permissions drill-down over tools JSON: effective allow/ask/deny per tool with floor locks; a mutating tool reachable via a floor allow is flagged by name

**Examples:**

```bash
memnoth permissions-drill '{"tools":[{"tool":"mem_add_fact","decision":"allow","floor":"deny"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a tools (or rows) array of {tool, decision, floor} objects, or a top-level tools array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PILOT-PROGRAMME

### `memnoth pilot-programme`

Pilot programme receipt over one pilots JSON argument: only qualified pilots enter the denominator, unqualified pilots are excluded by name, and with no qualified pilot the success rate is null rather than assumed

**Examples:**

```bash
memnoth pilot-programme '{"pilots":[{"id":"alpha","qualified":true,"succeeded":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a pilots array of {id, qualified, succeeded} objects, or a bare array of [id, qualified, succeeded] triples

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PILOT-RECEIPTS

### `memnoth pilot-receipts`

Published-pilot gate over pilots JSON: the gate is live only when three distinct pilots published a receipt; a kill names the gap

**Examples:**

```bash
memnoth pilot-receipts '{"pilots":[{"id":"c1","kind":"course","published_receipt":true},{"id":"c2","kind":"lab","published_receipt":true},{"id":"c3","kind":"course","published_receipt":true}]}'
```

**Required arguments:**

- `--input` (json) — An array of {id, kind, published_receipt} rows, or an object with a pilots array; kind is optional and recorded verbatim

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PIN-HASH

### `memnoth pin-hash`

Sync-schema pin hash over one JSON argument: canonical hash of name, schema and annotations; a supplied pinned hash that differs is drift and blocks at publish

**Examples:**

```bash
memnoth pin-hash '{"name":"notes","schema":"{...}"}'
```

**Required arguments:**

- `--input` (json) — JSON object: name and schema strings, optional annotations, plus an optional pinned hash to gate against

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PINNED-PACKS

### `memnoth pinned-packs`

Pinned context packs over pin, items and trimmed JSON: kept entries are published only under a non-blank pin, and every trimmed entry is named in the receipt with its reason

**Examples:**

```bash
memnoth pinned-packs '{"pin":"pack-1","items":["alpha"],"trimmed":["stale"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a pin string, an items array of strings, and a trimmed array of strings

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PLAIN-MODE

### `memnoth plain-mode`

Plain-mode sweep over lines and plain JSON: in plain mode every decorative drawing glyph becomes a space, one per glyph, and the rendered lines are re-swept and counted fresh

**Examples:**

```bash
memnoth plain-mode '{"lines":["ready"],"plain":true}'
```

**Required arguments:**

- `--input` (json) — JSON object with a required lines array of strings and an optional plain boolean, default true

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PLAN

### `memnoth plan`

Set or show the session plan

**Examples:**

```bash
memnoth plan
```

**Optional arguments:**

- `--name` (string) — Session name
- `--enable` (bool) — Enable plan mode (default: false)
- `--disable` (bool) — Disable plan mode (default: false)
- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PLAN-MODE

### `memnoth plan-mode`

Plan-mode gate over op/mode/approved JSON: entering Plan is always read-only and chat-only; Plan moves to Build only when approved, unknown modes fail closed to Plan

**Examples:**

```bash
memnoth plan-mode '{"op":"transition","mode":"plan","approved":true}'
```

**Required arguments:**

- `--input` (json) — JSON object with an op/action (enter_plan, transition or may_write), a mode/current string and an approved boolean; --op, --action, --mode, --current and --approved flags win

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## POISON-QUARANTINE

### `memnoth poison-quarantine`

Poisoned-memory quarantine gate over one scores JSON argument: a higher score is better and propagation ships only on a strictly positive gain over keys present in both the local and hosted slices

**Examples:**

```bash
memnoth poison-quarantine '{"local":[["k",0.5]],"hosted":[["k",0.9]]}'
```

**Required arguments:**

- `--input` (json) — JSON object with local and hosted score pairs, each an array of [key, score] rows or a key-to-score map; scores may be integers or fractions

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## POLICY-DECIDE

### `memnoth policy-decide`

Policy decision over tier, mode and autonomy JSON: allow, ask or deny with the deciding rule id; an unknown tier fails closed to T0, an unknown mode or autonomy to ask, so nothing is waived on a guess

**Examples:**

```bash
memnoth policy-decide '{"tier":"T2","mode":"build","autonomy":"ask"}'
```

**Required arguments:**

- `--input` (json) — JSON object with tier (T0..T3 or its wire word), mode (ask, plan, build, debug or review) and autonomy (ask, accept-edits or auto) strings

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PREFETCH

### `memnoth prefetch`

Shadow-mode predictive prefetch receipt from observed turn signals

Reads turn signals as a JSON array plus used, wasted and missed counters, plans candidates in shadow mode, and returns the receipt. Nothing is served or injected.

**Examples:**

```bash
memnoth prefetch --signals '[{"piece_ref":"a","kind":"fact","used":true,"at_ms":1}]' --used 1
```

**Optional arguments:**

- `--signals` (string) — Turn signals as a JSON array of {piece_ref,kind,used,at_ms} objects (default: "")
- `--used` (integer) — Offered pieces the next prompt actually used (default: 0)
- `--wasted` (integer) — Offered pieces that were given room but never used (default: 0)
- `--missed` (integer) — Needed pieces that were not predicted at all (default: 0)
- `--threshold` (float) — Selection threshold in 0.0..=1.0 (default: 0.5)
- `--min_support` (integer) — Minimum per-reference support before a candidate is emitted (default: 1)
- `--graph_generation` (integer) — Graph generation the candidates are compiled against (default: 0)
- `--git_head` (string) — Git HEAD the candidates are compiled against (default: "")
- `--vault_as_of` (integer) — Vault as-of time in Unix seconds the candidates are compiled against (default: 0)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PRESENCE-VERIFY

### `memnoth presence-verify`

Registry presence verify over listings JSON: verified only when a listing named memnoth is present with a live detail page; missing and dead-detail listings are named, dot-form names flagged

**Examples:**

```bash
memnoth presence-verify '{"listings":[{"name":"ai.astrivya/memnoth","detail_live":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a listings array of {name, detail_live} rows; --listings flag wins

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PRICE-NOTICE

### `memnoth price-notice`

Pricing policy pack notice over one change JSON argument: a change is compliant only with the required notice period and grandfathering; each violation is named with its gap

**Examples:**

```bash
memnoth price-notice '{"change":{"announced_at_ms":1700000000000,"effective_at_ms":1707776000000,"grandfathers_existing":true}}'
```

**Required arguments:**

- `--input` (json) — JSON object with announced_at_ms, effective_at_ms and grandfathers_existing, flat or nested under change

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PRIVACY

### `memnoth telemetry status`

Show telemetry status (what's collected, current state)

**Examples:**

```bash
memnoth telemetry status
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth telemetry on`

Enable telemetry collection

**Examples:**

```bash
memnoth telemetry on
```

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth telemetry off`

Disable telemetry collection

**Examples:**

```bash
memnoth telemetry off
```

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth privacy status`

Show privacy status and what data leaves the machine

**Examples:**

```bash
memnoth privacy status
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth privacy on`

Enable telemetry collection (default: on while telemetry is in beta)

**Examples:**

```bash
memnoth privacy on
```

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth privacy off`

Disable telemetry collection (no telemetry data leaves machine)

**Examples:**

```bash
memnoth privacy off
```

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth privacy mode`

Set privacy mode: metadata-only, balanced, open

**Examples:**

```bash
memnoth privacy mode metadata-only
```

**Required arguments:**

- `--mode` (enum) — Privacy mode: metadata-only, balanced, open

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth privacy show-data`

Show what data would be sent in a sync

**Examples:**

```bash
memnoth privacy show-data
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PROCUREMENT-KIT

### `memnoth procurement-kit`

Procurement-kit readiness over one answers JSON argument: an answer resolves only when its evidence artefact is present and dated; every other answer is named in gaps with its reason

**Examples:**

```bash
memnoth procurement-kit '{"answers":[{"question":"encryption?","evidence":"audit-2026","dated":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an answers array of {question, evidence, dated} rows; explicit --answers wins

**Optional arguments:**

- `--answers` (json) — Answers as a JSON array of answer rows (default: {})

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PRODUCT

### `memnoth update`

Check for and apply updates

**Examples:**

```bash
memnoth update --check
```

**Optional arguments:**

- `--check` (bool) — Only check for updates, don't apply (default: false)
- `--channel` (string) — Release channel to check/use (default: "")
- `--version` (string) — Specific version to install (e.g. 0.3.1) (default: "")
- `--no-verify` (bool) — Install without verifying the release signature (default: false)
- `--list` (bool) — List the versions this release host advertises, without installing (default: false)
- `--history` (bool) — Show the updates recorded on this machine, without installing (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth install`

Install this memnoth build into the install directory

**Examples:**

```bash
memnoth install
```

**Optional arguments:**

- `--force` (bool) — Force reinstall even if already installed (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth uninstall`

Uninstall memnoth

**Examples:**

```bash
memnoth uninstall --keep-state
```

**Optional arguments:**

- `--keep_state` (bool) — Keep configuration and state files (default: false)
- `--yes` (bool) — Answer yes without asking (default: false)
- `--dry_run` (bool) — Show what would be uninstalled without uninstalling (default: false)

**Overlay:** `Confirm` | **Danger:** `Destructive` | **Auth:** `None`

---

### `memnoth setup`

First-run setup: vault, code graph, auth, MCP, provider, config

**Examples:**

```bash
memnoth setup --yes
```

**Optional arguments:**

- `--skip` (string) — Skip steps (comma-separated: vault,graph,auth,mcp,completions,provider,config,sandbox) (default: "")
- `--yes` (bool) — Accept defaults, don't prompt (default: false)

**Overlay:** `Wizard` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth open`

Open a deep-link to the memnoth cloud console

**Examples:**

```bash
memnoth open usage
```

**Optional arguments:**

- `--page` (string) — Console page: dashboard, projects, sessions, settings, usage, org, teams, api-keys, workspaces (default: "dashboard")
- `--project-id` (string) — Project ID (for projects page) (default: "")
- `--session-id` (string) — Session ID (for sessions page) (default: "")
- `--no-browser` (bool) — Don't open the browser automatically (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth serve`

Serve the graph and vault over a local HTTP API

**Examples:**

```bash
memnoth serve --port 3030
```

**Optional arguments:**

- `--port` (integer) — Port to listen on (default: 3030)
- `--host` (string) — Host to bind to (default: "127.0.0.1")
- `--cors` (bool) — Enable CORS for all origins (default: false)
- `--token` (string) — Bearer token every request must present (default: "")
- `--graph-path` (string) — Path to serve the kg index from (default: "")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth batch`

Fan a task out across isolated worktrees

**Examples:**

```bash
memnoth batch "split the migration" --workers 4
```

**Required arguments:**

- `--task` (string) — Task description

**Optional arguments:**

- `--workers` (integer) — Number of workers to spawn (default: 4)
- `--command` (string) — Command to run in each worker (e.g. cargo test) (default: "")
- `--claim-glob` (string) — Path glob for claims (default: "")
- `--claim-ttl` (integer) — Claim TTL in seconds (default: 1800)
- `--workdir` (string) — Working directory relative to worktree root (default: "")
- `--format` (enum) — Output format (default: "text")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth parallel`

Run one command in parallel across worktrees

**Examples:**

```bash
memnoth parallel cargo test
```

**Required arguments:**

- `--command` (string) — Command to execute

**Optional arguments:**

- `--targets` (string) — Target worktree names or branches (empty = all non-main worktrees) (default: "")
- `--args` (string) — Arguments to pass to the command (default: "")
- `--max-concurrent` (integer) — Maximum concurrent executions (default: 4)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth feedback send`

Send feedback to the memnoth team

**Examples:**

```bash
memnoth feedback send "the palette is hard to reach"
```

**Required arguments:**

- `--message` (string) — Feedback message

**Optional arguments:**

- `--category` (string) — Feedback category (default: "general")
- `--include-context` (bool) — Include session/vault context with feedback (default: false)

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth watch`

Watch files and reindex incrementally

**Examples:**

```bash
memnoth watch --once
```

**Optional arguments:**

- `--port` (integer) — Port to serve file watch events (optional, for editor integration)
- `--debounce` (integer) — Debounce interval in milliseconds (default: 500)
- `--vault-changes` (bool) — Also watch vault files for changes (default: false)
- `--once` (bool) — Run once and exit (no continuous watch) (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth demo`

Offline vault demo: decision, believed-at, superseded-by, source/commit, both contradiction sides

**Examples:**

```bash
memnoth demo
```

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## PROFILE-CAPS-CORE

### `memnoth profile-caps-core`

Resolve one model profile with bounded capability caps

Matches a model exactly against a caller-supplied profile list. An unknown, blank or duplicated model is a named refusal; offers above a declared cap are clamped and named. Price labels are relayed, never computed. Writes nothing.

**Examples:**

```bash
memnoth profile-caps-core '{"model":"m1","profiles":[{"model":"m1"}]}'
```

**Optional arguments:**

- `--input` (json) — JSON object with a model, profiles array and optional offered caps (default: {})

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PROFILE-INTENT

### `memnoth profile-intent`

MCP profile intent precedence over layers JSON: an explicit deny at any level vetoes every allow, then the most-specific present layer decides; silence fails closed to disabled

**Examples:**

```bash
memnoth profile-intent '{"layers":[{"scope":"default","enabled":true},{"scope":"host","enabled":false}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an optional layers array of {scope, enabled} rows; scope is default, project, host or host-project; enabled defaults to false

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PROJECT-TEMPLATE

### `memnoth project-template`

Project-scope template over one JSON argument: build one project or global MCP server entry from scope, server and argv, or report whether a project entry shadows a global one

**Examples:**

```bash
memnoth project-template '{"scope":"project","server":"memnoth","argv":["memnoth","mcp","serve"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with scope (project or global), server and argv array for a template, or project and global booleans for a shadow check

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PROJECTS

### `memnoth projects list`

List the projects this credential can see

**Examples:**

```bash
memnoth projects list
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth projects create`

Create a project

**Examples:**

```bash
memnoth projects create payments
```

**Required arguments:**

- `--name` (string) — Project name

**Optional arguments:**

- `--visibility` (enum) — Who can see it without a grant: org or restricted (default: "org")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth projects rename`

Rename a project

**Examples:**

```bash
memnoth projects rename prj_123 payments-api
```

**Required arguments:**

- `--id` (string) — Project id
- `--name` (string) — The new name

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth projects delete`

Delete a project. Its sessions are kept, unassigned

**Examples:**

```bash
memnoth projects delete prj_123 --yes
```

**Required arguments:**

- `--id` (string) — Project id

**Optional arguments:**

- `--yes` (bool) — Delete without asking for confirmation (default: false)

**Overlay:** `Confirm` | **Danger:** `Destructive` | **Auth:** `Cloud`

---

### `memnoth projects use`

File every session from this machine under a project

**Examples:**

```bash
memnoth projects use prj_123
```

**Optional arguments:**

- `--id` (string) — Project id to file sessions under (default: "")
- `--clear` (bool) — Stop filing sessions under a project; they report as unassigned again (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `Cloud`

---

### `memnoth projects unassigned`

List the sessions no project has claimed yet

**Examples:**

```bash
memnoth projects unassigned
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth projects file`

File one already-recorded session under the current project

**Examples:**

```bash
memnoth projects file sess_123
```

**Required arguments:**

- `--session` (string) — Session id, as `mn projects unassigned` prints it

**Optional arguments:**

- `--project` (string) — File into this project instead of the one `mn projects use` stored (default: "")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth projects access list`

List a project's grants and each member's effective level

**Examples:**

```bash
memnoth projects access list prj_123
```

**Required arguments:**

- `--id` (string) — Project id, as `mn projects list` reports it

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth projects access grant`

Grant a person or a team one level on a project (exactly one of --user/--team)

**Examples:**

```bash
memnoth projects access grant prj_123 --user user_1 --level developer
```

**Required arguments:**

- `--id` (string) — Project id, as `mn projects list` reports it
- `--level` (string) — Level to grant: viewer, developer or admin

**Optional arguments:**

- `--user` (string) — User id to grant (exactly one of --user/--team) (default: "")
- `--team` (string) — Team id to grant (exactly one of --user/--team) (default: "")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth projects access revoke`

Revoke a person's or a team's grant on a project (exactly one of --user/--team)

**Examples:**

```bash
memnoth projects access revoke prj_123 --team team_1
```

**Required arguments:**

- `--id` (string) — Project id, as `mn projects list` reports it

**Optional arguments:**

- `--user` (string) — User id to revoke (exactly one of --user/--team) (default: "")
- `--team` (string) — Team id to revoke (exactly one of --user/--team) (default: "")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth projects set-visibility`

Change who can see a project without a grant: org or restricted

**Examples:**

```bash
memnoth projects set-visibility prj_123 restricted
```

**Required arguments:**

- `--id` (string) — Project id, as `mn projects list` reports it
- `--visibility` (string) — New visibility: org or restricted

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

## PROMPT-GATING

### `memnoth prompt-gating`

Prompts/resources profile gating over one JSON argument: instruction-bearing surfaces are exposed only on an exact profile match; withheld surfaces contribute a count, never a body

**Examples:**

```bash
memnoth prompt-gating '{"profile":"full","surfaces":[{"kind":"prompt","profile":"full","body":"hi"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an optional profile string and a surfaces array of {kind, profile, body} objects

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PROOF

### `memnoth proof-tours`

Score community proof tours: only unaided reruns count

One JSON object: {"tours": [{"steps": [...], "aide": false}]}, or one flat tour. A step is a rerun when its label leads with `rerun:`; aided reruns are reported in their own field and stay in the denominator. Writes nothing.

**Examples:**

```bash
memnoth proof-tours '{"tours":[{"steps":["rerun: build"],"aide":false}]}'
```

**Required arguments:**

- `--input` (json) — JSON object: tours array, or one flat tour {steps, aide}

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PROPOSALS-WALL

### `memnoth proposals-wall`

Proposals wall over path and facts JSON: only a proposed write is admitted, deduped expiry-first; a direct assert is refused and carries no facts

**Examples:**

```bash
memnoth proposals-wall '{"path":"proposed","facts":[{"text":"fact-a","expiry":100},{"text":"fact-a","expiry":50}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a path of direct or proposed and a facts array of {text, expiry} objects (or [text, expiry] pairs, or bare strings)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PROTOCOL-NEGOTIATION

### `memnoth protocol-negotiation`

Protocol version negotiation over one JSON argument: the newest mutual version is selected, fail-closed when none matches; the discover fields travel with the receipt

**Examples:**

```bash
memnoth protocol-negotiation '{"clientVersions":["2026-07-28"]}'
```

**Required arguments:**

- `--input` (json) — A bare array of version strings, or an object with the offer under clientVersions, client_versions, supportedVersions, protocolVersions, or a single clientVersion / protocolVersion

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PROVENANCE-CHAIN

### `memnoth provenance-chain`

Walk a sealed provenance receipt chain from steps JSON: genesis to terminal hashes in order, broken links refused

**Examples:**

```bash
memnoth provenance-chain '[{"id":"ingest","from":"","to":"extract","hash":"h1:..."}]'
```

**Required arguments:**

- `--steps` (json) — Steps JSON array of {id, from, to, hash} objects, or an object with a steps array plus optional secret and verify_id

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PROVIDER

### `memnoth connect add`

Add or update a provider configuration

**Examples:**

```bash
memnoth connect add --provider anthropic --model claude-sonnet-4-5
```

**Optional arguments:**

- `--provider` (string) — Provider name (e.g. anthropic, openai, openrouter) (default: "")
- `--api-key` (string) — API key for the provider (default: "")
- `--base-url` (string) — Base URL for the provider (custom endpoints/gateways) (default: "")
- `--model` (string) — Model ID to use with this provider (default: "")
- `--non-interactive` (bool) — Run in non-interactive mode (requires --provider and --api-key) (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth connect list`

List configured providers

**Examples:**

```bash
memnoth connect list
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth connect remove`

Remove a provider configuration

**Examples:**

```bash
memnoth connect remove openrouter
```

**Required arguments:**

- `--name` (string) — Provider name to remove

**Overlay:** `Confirm` | **Danger:** `Destructive` | **Auth:** `None`

---

### `memnoth connect test`

Test connection to a provider

**Examples:**

```bash
memnoth connect test
```

**Optional arguments:**

- `--provider` (string) — Provider name to test (defaults to the configured provider) (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PROVIDER-PLANS

### `memnoth provider-plans`

Provider plans over provider/plans JSON: only the exact provider's plans are returned, with that provider's own usage endpoint; an unknown provider yields an empty list and a null endpoint, never a substitute

**Examples:**

```bash
memnoth provider-plans '{"provider":"provider-a","plans":[{"provider":"provider-a","endpoint":"https://provider-a.example/usage","allowance_calls":1000}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a provider string and a plans array of {provider, endpoint, allowance_calls} objects

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PTY-BUDGET

### `memnoth pty-budget`

PTY budget over waits/budget JSON: typed stable waits consumed in order against one cumulative budget token; a timeout names the needle that crossed it, and silence never passes

**Examples:**

```bash
memnoth pty-budget '{"budget_ms":500,"waits":[{"needle":"ready","appeared_after_ms":120}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a required unsigned budget_ms and a waits array of {needle, appeared_after_ms} objects

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PUSH-APPROVALS

### `memnoth push-approvals`

Out-of-band push approval over one JSON argument: admitted only when the approved hash equals the packet SHA-256 and the decision time is strictly before expiry

**Examples:**

```bash
memnoth push-approvals '{"packet":{"text":"hello","expires_at_ms":2000},"approved_hash":"<sha256>","now_ms":1000}'
```

**Required arguments:**

- `--input` (json) — JSON object: {packet: {text, expires_at_ms}, approved_hash, now_ms}, or the same fields flat at the top level

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PWD

### `memnoth pwd`

Print this session's working directory, its trust state, and the previous directory

**Examples:**

```bash
memnoth pwd
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## QUARANTINE-SERVICE

### `memnoth quarantine-service`

Quarantine service over one JSON argument: local scores gate hosted scores before they propagate, with a verdict per key

**Examples:**

```bash
memnoth quarantine-service '{"local":[["a",0.1]],"hosted":[["a",0.9]]}'
```

**Required arguments:**

- `--input` (json) — JSON object with local and hosted arrays of [key, score] pairs and an optional action of evaluate

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## QUERY-VERB-UNIFIER

### `memnoth query-verb-unifier`

Single query admission surface over one aliases JSON argument: aliases are admitted only at the declared precision; label drift and ambiguous names are refused

**Examples:**

```bash
memnoth query-verb-unifier '{"declared_precision":"symbol","aliases":[{"name":"sym","target":"kg.symbol","precision":"symbol"}],"fixtures":[{"alias":"sym","expected_target":"kg.symbol"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a declared_precision string, an aliases array of {name, target, precision} rows and an optional fixtures array of {alias, expected_target} parity rows

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## RECAP

### `memnoth recap`

One-line session summary

**Examples:**

```bash
memnoth recap
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## RECEIPT

### `memnoth receipt write`

Measure `HEAD` (or --commit) and write its receipt

**Examples:**

```bash
memnoth receipt write
```

**Optional arguments:**

- `--commit` (string) — Revision to measure, show or verify; defaults to HEAD (default: "")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth receipt show`

Print the receipt for a commit

**Examples:**

```bash
memnoth receipt show --commit HEAD~1
```

**Optional arguments:**

- `--commit` (string) — Revision to measure, show or verify; defaults to HEAD (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth receipt verify`

Verify a receipt against the commit it describes

**Examples:**

```bash
memnoth receipt verify
```

**Optional arguments:**

- `--commit` (string) — Revision to measure, show or verify; defaults to HEAD (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## RECEIPT-ARTIFACTS

### `memnoth receipt-artifacts`

Shareable receipt-artefact kernel over one JSON argument: bounded mint/verify of a labelled packet with a recomputable digest; not the full receipt subsystem or a pilot gate

**Examples:**

```bash
memnoth receipt-artifacts '{"action":"mint","label":"change-1","body":{"commit":"abc123"}}'
```

**Required arguments:**

- `--input` (json) — JSON object with an action of mint or verify, a body value, an optional label, and packet_digest when verifying

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## RECEIPTS

### `memnoth receipt`

Show and verify a turn receipt

**Examples:**

```bash
memnoth receipt --verify
```

**Optional arguments:**

- `--turn` (string) — Turn number (default: "last")

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

## REDO

### `memnoth redo`

Redo the last undone turn

**Examples:**

```bash
memnoth redo
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## REFERENCE-ARCHITECTURE

### `memnoth reference-architecture`

Reference architecture drift over one JSON argument: documented claims are checked against shipped lanes and every gap is named

**Examples:**

```bash
memnoth reference-architecture '{"claims":[["docs",true]],"lanes":[["docs",true]]}'
```

**Required arguments:**

- `--input` (json) — JSON object with claims and lanes matrices of {name, shipped} rows or [name, boolean] pairs

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## REGISTRY-LISTINGS

### `memnoth registry-listings`

Count live (verified) registry listings per shelf from a listings JSON batch

**Examples:**

```bash
memnoth registry-listings --listings '{"listings":[{"name":"skills/review","version":"1.0.0","verified":true}]}'
```

**Optional arguments:**

- `--listings` (json) — Listings batch as JSON: an object with a listings array, or the array itself; each row is {name, version, verified}

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## REHEARSALS

### `memnoth rehearsals`

Predict and replay a simulated incident rehearsal from JSON

One JSON object: an incident bundle string to predict and replay, or a whole mn-rehearsals/1 receipt to replay as-is. Below the evidence bar the rehearsal is report-only and never executed. Writes nothing and touches no live system.

**Examples:**

```bash
memnoth rehearsals '{"incident":"incident: checkout-latency\nexpect: contained\nsignal: retry-budget observed\nsignal: rollback-ready observed\nsignal: oncall-ack observed"}'
```

**Required arguments:**

- `--input` (json) — JSON object with an incident bundle string, or a prediction receipt

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## RELEASE-SIGNATURE

### `memnoth release-signature`

Release-verification kernel over one attestations JSON argument: bounded, I/O-free fail-closed decisions; not the full release gate or a pilot gate

**Examples:**

```bash
memnoth release-signature '{"artifacts":[],"previous_versions":[],"rollback_to":""}'
```

**Required arguments:**

- `--input` (json) — JSON object with an artifacts array of name/digest/signature_valid/digest_matches rows, plus optional previous_versions and rollback_to

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## REMEDY-TABLE

### `memnoth remedy-table`

Error-recovery remedy table over code/table JSON: a known code renders its cause, fix and run as one exact line; an unknown code is refused by name with no generic fallback row

**Examples:**

```bash
memnoth remedy-table '{"code":"MN_VAULT_LOCKED","table":[{"code":"MN_VAULT_LOCKED","cause":"vault is locked","fix":"close the holding process","run":"mn vault status"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a code string and a table array of {code, cause, fix, run} objects, or a single remedy object

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## REMEMBERED-GRANTS

### `memnoth remembered-grants`

Remembered-grants skip decision over grants, pattern, tier and now JSON: an exact fresh grant at a grantable tier skips the prompt unless a revoked, expired or tier-3 exact-match grant vetoes it

**Examples:**

```bash
memnoth remembered-grants '{"pattern":"run_command","tier":2,"now_ms":1500,"grants":[{"pattern":"run_command","tier":2,"expires_at_ms":2000,"revoked":false}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with pattern and tier, a now_ms unsigned integer (or its now alias) and a grants array of {pattern, tier, expires_at_ms, revoked} objects

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## RENAME

### `memnoth rename`

Rename the current session, keeping its id and path

**Examples:**

```bash
memnoth rename <name>
```

**Required arguments:**

- `--name` (string) — The new session name

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## REPLAY-PIECES

### `memnoth replay-pieces`

Replay pieces over lines JSON: a settled turn is re-derived from persisted piece ids in order; a torn final line is skipped and counted, a malformed middle line fails naming its line number

**Examples:**

```bash
memnoth replay-pieces '{"lines":["p-001|user|hello","p-002|assistant|settled"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a lines array of id|kind|text strings; --lines flag wins

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## REPOMAP-PACKING

### `memnoth repomap-packing`

Repomap packing over one syms/budget/map_enabled JSON argument: mentions rank first, the chat boost breaks ties, a common definer goes last, packing is a byte-exact prefix, and map-off packs nothing honestly

**Examples:**

```bash
memnoth repomap-packing '{"syms":[{"name":"alpha","mentions":9,"bytes":4}],"budget":100,"map_enabled":true}'
```

**Required arguments:**

- `--input` (json) — JSON object with a syms (or symbols) array of {name, mentions, in_chat, common_definer, bytes} rows, a budget (or budget_bytes) integer, and optional map_enabled

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## RESUMABILITY

### `memnoth resumability`

Notifications resumability over one JSON argument: bounded cursor replay after after_seq, with list_changed subscription and listening state echoed, never a claimed delivery

**Examples:**

```bash
memnoth resumability '{"events":[{"seq":1,"kind":"tools"}],"after_seq":0,"cap":10}'
```

**Required arguments:**

- `--input` (json) — JSON object with an events array of {seq, kind} rows, after_seq, cap, and the caller's list_changed_subscribed and listening flags

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## RETRIEVAL-EXPERIMENTS

### `memnoth retrieval-experiments`

Replay the offline retrieval experiments and print the receipt

**Examples:**

```bash
memnoth retrieval-experiments --arm all
```

**Optional arguments:**

- `--arm` (string) — Arm to replay, or all (default: "all")
- `--fixture` (string) — Fixture to replay: committed, no-held-out or empty (default: "committed")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## REVIEW-BOTS

### `memnoth review-bots`

Pre-merge review-bot suggestions over one findings JSON argument: a suggestion exists only with its trim receipt, a finding without one is named as blocked, and the counts always reconcile

**Examples:**

```bash
memnoth review-bots '{"findings":[{"file":"src/pay.rs","claim":"retry is unbounded","trim_receipt":"trim-1"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a findings array of {file, claim, trim_receipt} rows, [file, claim, trim_receipt] triples, or [head, trim_receipt] pairs

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## REVIEW-INBOX

### `memnoth review-inbox`

Review inbox: approve, decline or undo one inferred memory

**Examples:**

```bash
memnoth review-inbox --action approve --id inferred/stack --inbox '[{"id":"inferred/stack","disposition":"pending"}]'
```

**Required arguments:**

- `--action` (enum) — Action: approve, decline or undo
- `--id` (string) — Id of the inferred memory in the inbox
- `--inbox` (json) — Inbox as a JSON array of id/disposition rows

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## REVIEW-JURY

### `memnoth review-jury`

Code-review jury over one JSON argument: counted verdict, dissent kept with each juror's rationale

**Examples:**

```bash
memnoth review-jury '{"jurors":[["a",true,"ok"],["b",false,"risky"]]}'
```

**Required arguments:**

- `--input` (json) — JSON object: jurors array of rows or [name, approve, rationale] triples, plus optional score and baseline together

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## REVISION-GUARD

### `memnoth revision-guard`

Revision-token concurrent-write gate over one JSON argument: a write applies only while the presented token still matches the document checksum; a stale token is refused with both checksums named, and a read-only document refuses before the token is compared

**Examples:**

```bash
memnoth revision-guard '{"checksum":"cbf29ce484222325","expected_checksum":"cbf29ce484222325","new_content":"v2"}'
```

**Required arguments:**

- `--input` (json) — JSON object with the document's current checksum, the writer's expected_checksum, the replacement new_content and an optional read_only flag

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ROUTING-CONSENT

### `memnoth routing-consent`

Routing consent loop over one proposals JSON argument: accept, decline and pending decisions are recorded in a receipt and no leaderboard is emitted

**Examples:**

```bash
memnoth routing-consent '{"proposals":[{"id":"p1","candidate":"c1","consent":"accept"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a proposals array of {id, candidate, consent} objects, or a bare array of the same rows; mode must be route

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ROUTING-HEADERS

### `memnoth routing-headers`

Routing-header decode over one JSON argument: Mcp-Method and Mcp-Name are both required and the method must match the expected method; missing or mismatched is refused by name

**Examples:**

```bash
memnoth routing-headers '{"headers":{"Mcp-Method":"tools/call","Mcp-Name":"mem_search"},"expected_method":"tools/call"}'
```

**Required arguments:**

- `--input` (json) — JSON object: headers as {name, value} pairs, [name, value] rows, a name-to-value map or flat beside expected_method, plus expected_method

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SAMPLING-GATE

### `memnoth sampling-gate`

Sampling, roots and elicitation gate over one JSON argument: admitted only when granted and eliciting, refused by name otherwise; ordinary requests pass through

**Examples:**

```bash
memnoth sampling-gate '{"kind":"sampling/createMessage","granted":true,"elicits":true}'
```

**Required arguments:**

- `--input` (json) — JSON object: kind (also method, request or type), granted and elicits booleans; absent flags read as false

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SANDBOX

### `memnoth sandbox`

Run a command in the sandbox, or set the sandbox up

**Examples:**

```bash
memnoth sandbox setup
```

**Required arguments:**

- `--command` (string) — Subcommand: test <cmd> or setup

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SANDBOX-CORPUS

### `memnoth sandbox-corpus`

Sandboxing corpus audit over spawns JSON: every unconfined spawn named by index and path, every secret-shaped environment value named by key only; values are never echoed

**Examples:**

```bash
memnoth sandbox-corpus '{"spawns":[{"path":"tools/helper","confined":true,"env":["MODE=release"]}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a spawns array of {path, confined, env} objects, or the bare spawns array; a missing confined is refused

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SANDBOX-PERMS

### `memnoth sandbox-perms`

Host sandbox permission translation over one kind/tier JSON: tier 0-3 map to deny/allow/ask/prompt-each-time through one table; an unknown kind or out-of-range tier fails closed to deny

**Examples:**

```bash
memnoth sandbox-perms '{"kind":"claude","tier":2}'
```

**Required arguments:**

- `--input` (json) — JSON object with a kind (or host) string and an unsigned tier integer

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SANDBOX-RED-TEAM

### `memnoth sandbox-red-team`

Autonomous red-team campaign board over one probes JSON argument: an escaped probe is a stop-ship refusal and an unknown verdict fails closed

**Examples:**

```bash
memnoth sandbox-red-team '{"probes":[{"id":"p1","verdict":"contained"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a probes array of {id, verdict} rows where verdict is contained or escaped, or a bare array of the same

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SCHEMA-LINT

### `memnoth schema-lint`

Tools-schema lint over one JSON argument: named failures across profiles with no green claim behind an empty input; only the checks the core enforces are claimed

**Examples:**

```bash
memnoth schema-lint '{"profiles":[{"name":"full","tools":[]}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an optional profiles array of {name, tools} objects and an optional destructive array of honestly destructive tool names

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SCHEMA-TAX

### `memnoth schema-tax`

Host schema tax over one tools JSON argument: loaded schema bytes are the tax, deferred schemas cost 0 while deferred under discovery-first loading

**Examples:**

```bash
memnoth schema-tax '{"tools":[{"host":"local","schema_bytes":120,"loaded":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a tools array of {host, schema_bytes, loaded} objects, or the bare tools array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SCIM-ORG-SCOPE-RECEIPT

### `memnoth scim-org-scope-receipt`

CLI-side SCIM org-scope receipt checker over supplied evidence: grades supplied token rows and org ids for one operation by named reason; verifies no token and reads no directory; not cloud enforcement and not proof a gate passed

**Examples:**

```bash
memnoth scim-org-scope-receipt '{"presented_digest":"d","token_rows":[{"org":"org-1","digest":"d","revoked":false}],"deployment_digest":null,"deployment_org":null,"org_ids":["org-1"],"operation":"list","target_org":"org-1"}'
```

**Required arguments:**

- `--input` (json) — JSON object with presented_digest, token_rows, deployment_digest, deployment_org, org_ids, operation and target_org

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SCIP-SEPARATION

### `memnoth scip-separation`

Precise-import tier separation over one occurrences JSON argument: compiler and lexical tiers stay apart and a mismatched source is refused, never relabelled

**Examples:**

```bash
memnoth scip-separation '{"occurrences":[{"symbol":"kg.status","tier":"scip","source":"compiler"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an occurrences array of {symbol, tier, source} rows; tier is scip or lexical and source is compiler or lexical

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SCIP-TIERS

### `memnoth scip-tiers`

SCIP precision tiers over one JSON argument: only a compiler-grade import is labelled precise; a lexical source stays lexical and an unrecognised source is reported unknown

**Examples:**

```bash
memnoth scip-tiers '{"sources":["scip-index","lexical-fallback"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a sources array of strings, a single source string, or a bare array of source strings

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SCOPE-SUBSCRIPTIONS

### `memnoth scope-subscriptions`

Scope transitions and subscriptions over one JSON argument: promotions, demotions and unchanged facts are receipted and a subscription fires only on change

**Examples:**

```bash
memnoth scope-subscriptions '{"scopes":["private","team"],"facts":[{"id":"f1","from":"private","to":"team","verified":true,"contradicted":false}],"subscriptions":[{"id":"s1","watch":"f1"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an ordered scopes array (low to high), a facts array of {id, from, to, verified, contradicted} rows and a subscriptions array of {id, watch} rows

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SELF-HEALING-GRAPH

### `memnoth self-healing-graph`

Heal a code-graph edge set from edges JSON: placeholder and model-suggested edges removed, nothing invented, no tier upgraded

**Examples:**

```bash
memnoth self-healing-graph '[["a","b","tree-sitter"],["a","c","placeholder"]]'
```

**Required arguments:**

- `--edges` (json) — Edges JSON array of [source, target, tier] rows, or an object with an edges array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SEMANTIC-DIFF

### `memnoth semantic-diff`

Offline semantic-diff kernel over one snapshots JSON argument: a bounded, I/O-free recomputation over two caller-supplied snapshots; not the full diff subsystem or a pilot gate

**Examples:**

```bash
memnoth semantic-diff '{"base":{"symbols":[]},"head":{"symbols":[]}}'
```

**Required arguments:**

- `--input` (json) — JSON object with base and head snapshot objects, each carrying a symbols array and an optional precision label

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SERVER-BUDGET

### `memnoth server-budget`

Admit or refuse one MCP server budget charge, with a receipt

**Examples:**

```bash
memnoth server-budget --server filesystem --cost 40 --budget '{"ceiling":100,"spent":0}'
```

**Required arguments:**

- `--server` (string) — The MCP server being charged
- `--cost` (integer) — Tokens this charge asks to spend
- `--budget` (json) — Budget as a JSON object: ceiling, plus optional spent and server

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SERVICES-DELIVERY

### `memnoth services-delivery`

Services delivery report over one engagements JSON argument: tracked hours are summed and conversion to a subscription is stated beside its denominator, so with no engagements the conversion rate is null rather than a fabricated zero

**Examples:**

```bash
memnoth services-delivery '{"engagements":[{"client":"acme","hours":10,"converted":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an engagements array of {client, hours, converted} objects

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SESSION

### `memnoth session start`

Open a new session

**Examples:**

```bash
memnoth session start --name payments
```

**Optional arguments:**

- `--name` (string) — Session name (default: "session")

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth session resume`

Resume a named session

**Examples:**

```bash
memnoth session resume --name payments
```

**Required arguments:**

- `--name` (string) — Session name to resume

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth session list`

List all sessions

**Aliases:** `ls`

**Examples:**

```bash
memnoth session list
```

**Overlay:** `Picker` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth session status`

Show current session status

**Examples:**

```bash
memnoth session status
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth session stop`

Stop the current session

**Examples:**

```bash
memnoth session stop --force
```

**Optional arguments:**

- `--name` (string) — Session name to stop (default: "")
- `--force` (bool) — Force stop without confirmation (default: false)

**Overlay:** `Confirm` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth ask`

Ask one question and print the answer

One provider turn without the screen: the prompt comes from the argument, `-p`, or stdin; output is text, one JSON envelope, or one event per line.

**Examples:**

```bash
memnoth ask "what changed in this repo?"
```

```bash
memnoth printf 'hello\n' | ask --output-format json
```

**Optional arguments:**

- `--prompt` (string) — Prompt; stdin when omitted (default: "")
- `--output-format` (enum) — Output shape: text, json, jsonl (default: "text")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SESSION-LEASE

### `memnoth session-lease`

Session-lease fenced claim over current/req JSON: a newer generation fences the holder out, an equal one held by another session needs a fork, and a redelivered idempotency key is already-applied; the receipt names the lease in effect

**Examples:**

```bash
memnoth session-lease '{"req":{"session":"s1","generation":2,"idem_key":"k1"}}'
```

**Required arguments:**

- `--input` (json) — JSON object with an optional current lease (or null) and a req lease of {session, generation, idem_key}

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SESSION-LIFECYCLE

### `memnoth session-lifecycle`

Session lifecycle over one op/id/lines JSON argument: continue names the last turn, fork copies without mutating the original, a torn tail is skipped and counted, and a missing session is refused by name

**Examples:**

```bash
memnoth session-lifecycle '{"op":"load_lenient","lines":["{\"turn\":1}"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an op (or action) string, plus a session object (id/name and turns) for continue/fork or a lines array for a lenient load; a flat id with turns is also taken

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SESSION-PK-RECEIPT

### `memnoth session-pk-receipt`

CLI-side session primary-key receipt checker over supplied evidence: grades supplied stored rows and one report by named outcome; writes no database and runs no migration; not cloud enforcement and not proof a gate passed

**Examples:**

```bash
memnoth session-pk-receipt '{"rows":[{"org":"org-1","id":"s1","owner":null}],"report":{"org":"org-1","id":"s1","owner":"u1"}}'
```

**Required arguments:**

- `--input` (json) — JSON object with a rows array of {org, id, owner} objects and a report object with the same three fields

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SETTLED-EVIDENCE

### `memnoth settled-evidence`

Settled evidence over settled/known JSON: tool, vault and dropped ids captured verbatim at settle with derived counts; when known ids are supplied, every unresolvable id is flagged by class and position

**Examples:**

```bash
memnoth settled-evidence '{"tool_ids":["tool-a"],"vault_ids":["vault-1"],"known":["tool-a","vault-1"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with optional tool_ids, vault_ids and dropped string arrays, plus an optional known string array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SHADOW-GIT

### `memnoth shadow-git`

Shadow checkpoint over op/files JSON: snapshot deep-copies a file map, restore makes the live map byte-identical to the checkpoint and counts changed paths

**Examples:**

```bash
memnoth shadow-git '{"op":"snapshot","files":{"a.txt":"hello"}}'
```

**Optional arguments:**

- `--input` (json) — JSON object with op snapshot (files map) or op restore (checkpoint or files map plus live map)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SHARED-DREAMING

### `memnoth shared-dreaming`

Shared dreaming fleet over one JSON argument: proposals with identical content fold into one Proposed entry keeping every origin, and merging never approves

**Examples:**

```bash
memnoth shared-dreaming '{"proposals":[{"id":"p1","content":"daily standup notes","origin":"host-a"},{"id":"p2","content":"daily standup notes","origin":"host-b"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a proposals array of {id, content, origin} rows (or a bare array)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SHARED-SESSIONS

### `memnoth shared-sessions`

Shared sessions over one JSON argument: a provenance packet enters shared memory only when a distinct approver reviews it; refusals stay named

**Examples:**

```bash
memnoth shared-sessions '{"packets":[{"author":"alice","approver":"bob","claim":"the window moved"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a packets array of {author, approver?, claim} rows (or one packet object); author and claim are required strings and approver must differ from author

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SHELF-DIFF

### `memnoth shelf-diff`

Shelf-vs-wire honesty diff over one shelf/wire JSON argument: every drifting key is named in sorted order; clean only when both sides are identical as (key, value) sets

**Examples:**

```bash
memnoth shelf-diff '{"shelf":{"alpha":"a-1"},"wire":[["alpha","a-1"]]}'
```

**Required arguments:**

- `--input` (json) — JSON object with shelf and wire sides, each an array of [key, value] pairs or a key-to-value map

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SIGNATURE

### `memnoth checkpoint`

Snapshot code, conversation, and vault metadata

**Examples:**

```bash
memnoth checkpoint --name pre-change
```

**Optional arguments:**

- `--name` (string) — Checkpoint name (default: "ckpt-auto")

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth delegate`

Delegate a task to a scoped subagent

**Examples:**

```bash
memnoth delegate scout map auth entry points
```

**Required arguments:**

- `--name` (string) — Agent name
- `--task` (string) — Task description

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth receipt`

Show and verify a turn receipt

**Examples:**

```bash
memnoth receipt --verify
```

**Optional arguments:**

- `--turn` (string) — Turn number (default: "last")

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth brief`

Session brief: primary action, pulse facts, quickstart

**Examples:**

```bash
memnoth brief
```

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

## SKILL

### `memnoth skills add`

Add a new skill from a SKILL.md file

**Examples:**

```bash
memnoth skill add ./SKILL.md
```

**Required arguments:**

- `--path` (string) — Path to the SKILL.md file to add

**Optional arguments:**

- `--name` (string) — Override the skill name (uses frontmatter name by default) (default: "")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth skills list`

List all installed skills

**Examples:**

```bash
memnoth skill list
```

**Optional arguments:**

- `--detail` (bool) — Show detailed information for each skill (default: false)
- `--tag` (string) — Filter by tag (default: "")

**Overlay:** `Picker` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth skills remove`

Remove a skill by name

**Examples:**

```bash
memnoth skill remove deploy-check
```

**Required arguments:**

- `--name` (string) — Name of the skill to remove

**Optional arguments:**

- `--force` (bool) — Force removal without confirmation (default: false)
- `--yes` (bool) — Answer yes without asking (default: false)
- `--dry_run` (bool) — Show what would be removed without removing anything (default: false)

**Overlay:** `Confirm` | **Danger:** `Destructive` | **Auth:** `None`

---

### `memnoth skills run`

Run a skill with arguments

**Examples:**

```bash
memnoth skill run deploy-check ENV=staging
```

**Required arguments:**

- `--name` (string) — Name of the skill to run

**Optional arguments:**

- `--args` (string) — KEY=VALUE arguments for the skill (default: "")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth skills edit`

Edit a skill's SKILL.md file

**Examples:**

```bash
memnoth skill edit deploy-check
```

**Required arguments:**

- `--name` (string) — Name of the skill to edit

**Optional arguments:**

- `--editor` (string) — Editor to use (defaults to $EDITOR or vi) (default: "")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## SKILL-DISCOVERY

### `memnoth skill-discovery`

Skill discovery preview/loader parity over one manifest JSON: a file loads only when valid and trusted, and preview and loader use the same selector so they cannot drift

**Examples:**

```bash
memnoth skill-discovery '{"files":[{"path":"SKILL.md","valid":true,"trusted":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a files array of {path, valid, trusted} rows, or a bare array of the same rows

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SKILL-EVOLUTION

### `memnoth skill-evolution`

Skill-evolution precision core over one JSON argument: per-skill precision carries its denominator, low-precision skills are named, and a rollback keeps the prior version

**Examples:**

```bash
memnoth skill-evolution '{"uses":[{"skill":"review","correct":true}],"history":["v1","v2"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a uses array of {skill, correct} rows and an optional history array of version strings

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SKILL-EVOLUTION-GATE

### `memnoth skill-evolution-gate`

Skill-evolution promote/rollback gate over one JSON argument: a named human promotes, automation may only demote, and a rollback keeps the bad version in history

**Examples:**

```bash
memnoth skill-evolution-gate '{"proposals":[{"id":"p1","risk_class":"evidence-repair","shadow":"trialled","replay_nonempty":true,"counterevidence_open":false,"proposer":"alice"}],"rollbacks":[]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a proposals array of {id, risk_class, shadow, replay_nonempty, counterevidence_open, proposer, promoter, attempted} rows and a rollbacks array of {from_digest, to_digest, actor, reason} rows

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SKILLS-LIBRARY

### `memnoth skills-library`

Shared skills/playbooks library over one JSON argument: export a pinned manifest with provenance, or import one that refuses a tampered body

**Examples:**

```bash
memnoth skills-library '{"skills":[{"id":"review-loop","body":"read the diff","pinned":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a skills array of {id, body, pinned?} rows to export, or a manifest object carrying skills rows and their hashes to import

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SPONSORED-PACKS

### `memnoth sponsored-packs`

Sponsored verified packs gate over cohorts JSON: live only with at least one prepaid and settled cohort; a prepaid cohort that has not settled does not count

**Examples:**

```bash
memnoth sponsored-packs '{"cohorts":[{"pack":"alpha-pack","prepaid":true,"settled":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a cohorts array of {pack, prepaid, settled} objects, or the bare cohorts array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## STAGED-RESTORE

### `memnoth staged-restore`

Stage, verify and swap a restore over one store/live/staged/checksum JSON argument: live is replaced only after the staged bytes checksum-verify; a mismatch or missing live is a refused receipt

**Examples:**

```bash
memnoth staged-restore '{"store":{"vault.db":"old-bytes"},"live":"vault.db","staged":"new-bytes","checksum":"b9b032d087ce84f7"}'
```

**Required arguments:**

- `--input` (json) — JSON object with store (path-to-string map), live, staged and checksum (expected FNV-1a-64 of the staged bytes)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## STARTUP-TRACE

### `memnoth startup-trace`

Startup trace check over segments/budgets JSON: over-budget and unbudgeted segments are named with their measured and budgeted milliseconds; empty evidence is unverified, never a pass

**Examples:**

```bash
memnoth startup-trace '{"segments":[{"name":"parse","ms":40}],"budgets":[{"name":"parse","budget_ms":100}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a segments array of {name, ms} objects and a budgets array of {name, budget_ms} objects or a name-to-ms object

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## STDIO-ONLY

### `memnoth stdio-only`

Stdio-only refusal over one JSON argument: only the stdio transport is admitted, http is refused as http-not-supported, other transports are refused by name, and trust is never granted

**Examples:**

```bash
memnoth stdio-only '{"transport":"stdio","trust_flag":false}'
```

**Required arguments:**

- `--input` (json) — JSON object with a transport string and an optional trust_flag boolean; the flag never grants trust

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## STEERING

### `memnoth steering`

Steering interrupts over one ops JSON argument: a steer raised while busy is enqueued, a mode change is staged, and both take effect only at the next tool boundary; nothing running is discarded

**Examples:**

```bash
memnoth steering '{"pending":["use the second file"],"boundary":false}'
```

**Required arguments:**

- `--input` (json) — JSON object with optional current_mode, a pending array of steers to enqueue, a staged array of modes to stage, and a boundary boolean; an ops array of enqueue/stage/boundary entries is also taken

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## STREAMING-RETRY

### `memnoth streaming-retry`

Streaming-resilience retry decision over attempt and retries_used JSON: a retry is advised only before the first delta and inside the retry budget; auth and post-delta failures always surface

**Examples:**

```bash
memnoth streaming-retry '{"attempt":"pre_delta_error","retries_used":1}'
```

**Required arguments:**

- `--input` (json) — JSON object with an attempt string (connect_error, auth_error, pre_delta_error, post_delta_error or success) and an optional unsigned retries_used

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SUMMARY-PROOF

### `memnoth summary-proof`

Proof-carrying summaries over one claims JSON argument: each line binds a source span and ledger id into a proof; a tampered span, ledger id or descendant is refused by name

**Examples:**

```bash
memnoth summary-proof '{"claims":[{"text":"a","span":"s1","ledger_id":"L1"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a claims array of leaf {text, span, ledger_id} or composite {text, children} rows, or a bare array of the same; empty is an honest empty receipt

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SUPPORT-BUNDLE

### `memnoth support-bundle`

Sync support-bundle receipt over steps/tail/env JSON: the tail is capped at 20 lines and shape-redacted, env is listed by name only, and no submitted value is echoed

**Examples:**

```bash
memnoth support-bundle '{"steps":[{"name":"spawn","ok":true}],"tail":["server ready"],"env_keys":["PATH"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with steps, tail and env_keys (or env); steps are {name, ok} rows or [name, ok] pairs, tail is strings, env values are discarded

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SYNC

### `memnoth sync status`

Show the encrypted-sync cursor

**Examples:**

```bash
memnoth sync status
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth sync now`

Pull the newest manifest, then push this vault

**Examples:**

```bash
memnoth sync now --phrase '…'
```

**Optional arguments:**

- `--phrase` (string) — Recovery phrase; falls back to MEMNOTH_SYNC_PHRASE (default: "")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth sync pause`

Stop automatic sync; explicit now still works

**Examples:**

```bash
memnoth sync pause
```

**Overlay:** `Confirm` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth sync restore`

Restore this vault from the newest manifest

**Examples:**

```bash
memnoth sync restore --phrase '…' --force
```

**Optional arguments:**

- `--phrase` (string) — Recovery phrase; falls back to MEMNOTH_SYNC_PHRASE (default: "")
- `--force` (bool) — Replace a vault that exists locally (default: false)

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

## SYNC-CONFLICTS

### `memnoth sync-conflicts`

Merge offline and incoming sync logs into a conflict receipt

**Examples:**

```bash
memnoth sync-conflicts --offline offline.json --incoming incoming.json
```

**Optional arguments:**

- `--offline` (string) — JSON file with the offline log; empty when omitted (default: "")
- `--incoming` (string) — JSON file with the incoming log; empty when omitted (default: "")
- `--key` (string) — Report only this belief key; repeat for more than one (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SYNC-V2

### `memnoth sync-v2`

Sync-v2 decision kernel over one replay JSON argument: bounded, I/O-free replay of reservations and commits; not the full sync transport or a pilot gate

**Examples:**

```bash
memnoth sync-v2 '{"state":{"head":0,"quota_remaining":10,"reservations":[]},"events":[]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a state object of head, quota_remaining and reservations, plus an ordered events array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SYNTHETIC-PERSONAS

### `memnoth synthetic-personas`

Synthetic personas over one JSON argument: a labelled persona renders text with a synthetic marker and a real person id is refused

**Examples:**

```bash
memnoth synthetic-personas '{"id":"reviewer","label":"Synthetic reviewer"}'
```

**Required arguments:**

- `--input` (json) — JSON object with a persona id and label (flat or nested under persona) plus an optional text, message or body to render

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TAIL-CHECKPOINT

### `memnoth tail-checkpoint`

Signed tail checkpoint over op/events/secret JSON: seal a list of events, or verify a presented list against a checkpoint offline; truncation, forks and reseals without the secret are refused

**Examples:**

```bash
memnoth tail-checkpoint '{"op":"checkpoint","events":["boot","login:alice"],"secret":"s3cret"}'
```

**Required arguments:**

- `--input` (json) — JSON object with op (checkpoint or verify), an events array of strings, a secret string, and a checkpoint object for verify

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TASK-CONTEXT-MANIFEST

### `memnoth task-context-manifest`

Task context load manifest over one JSON argument: each recorded load states loaded_from, as_of and its trim reasons

**Examples:**

```bash
memnoth task-context-manifest '{"task":"task-1","items":[{"loaded_from":"vault/note-7","as_of":"rev-3"}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a non-empty task string and an items array of {loaded_from, as_of, trim_reasons} context-load records

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TAX-BREAKUP

### `memnoth tax-breakup`

Tax-inclusive display breakup over one lines JSON argument: the lines must sum exactly to the displayed total; a mismatch names the total and its signed delta

**Examples:**

```bash
memnoth tax-breakup '{"lines":[{"base_micros":1000,"tax_micros":180}],"displayed_total_micros":1180}'
```

**Required arguments:**

- `--input` (json) — JSON object with a lines array of {base_micros, tax_micros} rows and displayed_total_micros

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TEAM

### `memnoth team`

Local-only team surface on this machine

**Examples:**

```bash
memnoth team
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth team namespace`

Vault namespaces that exist on this machine

**Examples:**

```bash
memnoth team namespace
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth team inbox`

Local proposal review inbox on this machine

**Examples:**

```bash
memnoth team inbox
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth team attribution`

Attribution recorded on this machine

**Examples:**

```bash
memnoth team attribution
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth team memory`

Team memory status on this machine: not available

**Examples:**

```bash
memnoth team memory
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TEAM-COMPLETENESS

### `memnoth team-completeness`

Team completeness over one JSON argument: one trim receipt per surface (offered = shown + trimmed), or a conflict pair with both sides preserved and no winner picked

**Examples:**

```bash
memnoth team-completeness '{"surfaces":[{"surface":"cli","shown":3,"trimmed":1}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a surfaces array of {surface, shown, trimmed} records (or a bare array), or a conflict pair {a, b}

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TEAM-CONTEXT-API

### `memnoth team-context-api`

Team context API over one JSON argument: an external scope is admitted only when listed; the eval suite names every mismatch with its denominator

**Examples:**

```bash
memnoth team-context-api '{"policy":{"allowed_scopes":["context:read"]},"scope":"context:read"}'
```

**Required arguments:**

- `--input` (json) — JSON object with a scope string, a policy object holding allowed_scopes (or allowed_scopes at the top level), and an optional evals array of {id, expected, actual} cases

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TEAM-CONTEXT-SEARCH

### `memnoth team-context-search`

Search team context across supplied rows, with a per-repo receipt for every row

**Examples:**

```bash
memnoth team-context-search exponential backoff --row repo-api=retry policy uses exponential backoff
```

**Required arguments:**

- `--query` (array) — The org-wide question

**Optional arguments:**

- `--row` (array) — One index row as SOURCE=CONTENT; repeat per repository in scope

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TEAM-MCP-REGISTRY

### `memnoth team-mcp-registry`

Admit or refuse one MCP server call against the team approved catalog: install approval is evidence, the catalog is the gate

**Examples:**

```bash
memnoth team-mcp-registry --server github --approved '["github","linear"]' --principal-approved
```

**Required arguments:**

- `--server` (string) — The MCP server whose call is checked
- `--approved` (json) — Team approved catalog as JSON: an array of server names, or an object with an approved array

**Optional arguments:**

- `--principal_approved` (bool) — The principal installed or individually approved this server; evidence only, never call permission (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TEAM-PACK

### `memnoth team-pack`

Build, preview or apply a team context pack

Build validates a pack manifest and returns its canonical hash. Preview trims for one viewer and returns counts by reason only. Apply plans first and is a dry run unless --apply is given.

**Examples:**

```bash
memnoth team-pack build --name cohort --owner owner-1
```

```bash
memnoth team-pack preview --pack <JSON>
```

```bash
memnoth team-pack apply --pack <JSON> --vault <PATH>
```

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## TEAM-ROUTING-CHECK

### `memnoth team-routing-check`

Honest team-routing check over tenant key plus teams JSON: an org-keyed key reports G8 team-vs-team isolation not achievable with the reason named, and an embedded team id isolates that team only; never claims isolation it cannot show

**Examples:**

```bash
memnoth team-routing-check '{"tenant_key":"org:acme+team","teams":["platform","growth"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a tenant_key string and an optional teams array of strings; --tenant-key and --teams flags win

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TEAM-RULES

### `memnoth team-rules`

Fold team rule contributions into one gate verdict

Reads rule contributions as JSON (an array of {name, effect} objects or [name, effect] pairs, or an object with a rules array), folds them with deny over ask over allow, and returns a receipt naming the deciding rule. Empty input fails closed to ask. Writes nothing.

**Examples:**

```bash
memnoth team-rules <JSON>
```

**Required arguments:**

- `--rules` (json) — JSON array of contributions, or an object with a rules array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TEAMMATE-PERSONA

### `memnoth teammate-persona`

Synthetic teammate personas over one cards JSON argument: a card ships only with an explicit synthetic flag and a non-empty label and role; anything else halts the run

**Examples:**

```bash
memnoth teammate-persona '{"cards":[{"label":"scout","role":"recon","synthetic":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a cards array of {label, role, synthetic} rows, or a bare array; synthetic must be exactly true or the whole run halts

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TEAMS

### `memnoth teams join`

Accept an invite code and join an organization

**Examples:**

```bash
memnoth teams join ABCD-EFGH
```

**Required arguments:**

- `--code` (string) — The invite code (XXXX-XXXX format, hyphen optional)

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth teams list`

List the org's teams

**Examples:**

```bash
memnoth teams list
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth teams create`

Create a team inside the org

**Examples:**

```bash
memnoth teams create platform
```

**Required arguments:**

- `--name` (string) — Team name

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth teams members`

Show one team: its people and the projects it reaches

**Examples:**

```bash
memnoth teams members team_1
```

**Required arguments:**

- `--id` (string) — Team id, as `mn teams list` reports it

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth teams rename`

Rename a team you manage

**Examples:**

```bash
memnoth teams rename team_1 platform-infra
```

**Required arguments:**

- `--id` (string) — Team id, as `mn teams list` reports it
- `--name` (string) — The new name

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth teams delete`

Delete a team you manage; its projects are untouched

**Examples:**

```bash
memnoth teams delete team_1 --yes
```

**Required arguments:**

- `--id` (string) — Team id, as `mn teams list` reports it

**Optional arguments:**

- `--yes` (bool) — Delete without asking for confirmation (default: false)
- `--dry_run` (bool) — Report what would be deleted; write nothing (default: false)

**Overlay:** `Confirm` | **Danger:** `Destructive` | **Auth:** `Cloud`

---

### `memnoth teams add-member`

Add an existing org account to a team by email

**Examples:**

```bash
memnoth teams add-member team_1 new@example.com
```

**Required arguments:**

- `--id` (string) — Team id, as `mn teams list` reports it
- `--email` (string) — Email of an account that is already a member of the org

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth teams remove-member`

Remove a member from a team by user id

**Examples:**

```bash
memnoth teams remove-member team_1 user_1
```

**Required arguments:**

- `--id` (string) — Team id, as `mn teams list` reports it
- `--user-id` (string) — User id of the member to remove, as `mn teams members` reports it

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth teams claim`

Claim a task from the shared board

**Examples:**

```bash
memnoth teams claim task_1
```

**Required arguments:**

- `--task-id` (string) — The task ID to claim

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth teams release`

Release a claimed task

**Examples:**

```bash
memnoth teams release task_1
```

**Required arguments:**

- `--task-id` (string) — The task ID to release

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth teams tasks`

List tasks on the shared board

**Examples:**

```bash
memnoth teams tasks --pending
```

**Optional arguments:**

- `--pending` (bool) — Show only pending tasks (default: false)
- `--in-progress` (bool) — Show only in-progress tasks (default: false)
- `--done` (bool) — Show only done tasks (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth teams inbox`

Show messages in your inbox

**Examples:**

```bash
memnoth teams inbox
```

**Optional arguments:**

- `--broadcast` (bool) — Include broadcast messages (default: false)
- `--ack` (bool) — Acknowledge all messages after reading (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth teams presence`

Show team presence (active sessions)

**Examples:**

```bash
memnoth teams presence
```

**Optional arguments:**

- `--stale` (bool) — Show stale sessions only (default: false)
- `--sync` (bool) — Check cloud identity reachability; presence stays local (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth teams lock`

Lock a file path for exclusive editing

**Examples:**

```bash
memnoth teams lock src/pay/**
```

**Required arguments:**

- `--path` (string) — The file path glob to lock

**Optional arguments:**

- `--ttl` (integer) — TTL in seconds (default: 1800 = 30 min) (default: 1800)

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth teams handoff`

Hand off a task to another team member

**Examples:**

```bash
memnoth teams handoff task_1 sam
```

**Required arguments:**

- `--task-id` (string) — The task ID to hand off
- `--target` (string) — The target session/user to hand off to

**Optional arguments:**

- `--message` (string) — Message to include with handoff (default: "")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth teams review`

Request a review for a task

**Examples:**

```bash
memnoth teams review task_1 sam
```

**Required arguments:**

- `--task-id` (string) — The task ID to request review for
- `--reviewer` (string) — The reviewer session/user

**Optional arguments:**

- `--message` (string) — Review message (default: "")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth teams audit`

Run an audit of team activity

**Examples:**

```bash
memnoth teams audit --range 7d
```

**Optional arguments:**

- `--range` (string) — Time range for audit (e.g. 24h, 7d, 30d) (default: "24h")
- `--session` (string) — Filter by session ID (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

## TELEMETRY-PRIVACY

### `memnoth telemetry-privacy`

Telemetry privacy over one JSON argument: collection only with explicit consent and no kill-switch, absolute paths redacted to workspace-relative ids, egress endpoints listed exactly as declared

**Examples:**

```bash
memnoth telemetry-privacy '{"action":"check","kill_switch":false,"consented":true}'
```

**Required arguments:**

- `--input` (json) — JSON object with action (check, redact or inventory), kill_switch and consented booleans, plus path or endpoints

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TEMPLATE-GALLERY

### `memnoth template-gallery`

Template gallery over one JSON argument: instantiate {{name}} placeholders or list forked templates; unknown ids are refused

**Examples:**

```bash
memnoth template-gallery '{"template":{"id":"welcome","body":"Hello {{name}}"},"vars":{"name":"Ada"}}'
```

**Required arguments:**

- `--input` (json) — JSON object with action instantiate or forks, a template object or template_id, a templates gallery, vars and used

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TEMPORAL-DISTILL

### `memnoth temporal-distill`

Distill one bi-temporal assertion into its canonical statement

One JSON object holding an assertion {valid_ms, known_ms, text} (flat or nested under assert), plus an optional raw answer. Returns the canonical believed(V,K) statement and, when raw is supplied, whether the raw answer is equivalent to it. Both clocks are compared exactly; nothing is written.

**Examples:**

```bash
memnoth temporal-distill '{"valid_ms":1735689600123,"known_ms":1735689742987,"text":"svc listens on 8080"}'
```

**Required arguments:**

- `--input` (json) — JSON object with valid_ms, known_ms and text, plus optional raw

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TEMPORAL-RECTANGLE

### `memnoth temporal-rectangle`

Bi-temporal rectangle over op/rect JSON: contains answers one (valid, known) point against a rectangle, intersect clamps two rectangles to their overlap or null when they are disjoint on either axis

**Examples:**

```bash
memnoth temporal-rectangle '{"op":"contains","rect":{"valid_from":10,"valid_to":20,"known_from":0,"known_to":5},"valid":15,"known":3}'
```

**Optional arguments:**

- `--input` (json) — JSON object with op contains (rect, valid, known) or op intersect (a, b rectangles)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TEXT-GEOMETRY

### `memnoth text-geometry`

Text geometry over one JSON argument: display width in terminal cells and single-line ellipsizing that never splits a wide character or exceeds the width budget

**Examples:**

```bash
memnoth text-geometry '{"text":"hello world","max_width":8}'
```

**Required arguments:**

- `--input` (json) — JSON object with a text string and an unsigned max_width in terminal cells

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## THEME-RESOLVER

### `memnoth theme-resolver`

Theme resolver over one JSON argument: environment theme beats config theme beats the default, and no_color forces the mono theme over every source

**Examples:**

```bash
memnoth theme-resolver '{"env_theme":"nord","config_theme":"cream","no_color":false}'
```

**Required arguments:**

- `--input` (json) — JSON object with optional env_theme and config_theme strings and an optional no_color boolean

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TIMEOUT-POLICY

### `memnoth timeout-policy`

Timeout policy over one JSON object: startup and call timeouts refused at zero, read-only disables the mutating list, writable needs explicit approval

**Examples:**

```bash
memnoth timeout-policy '{"startup_timeout_ms":30000,"call_timeout_ms":300000,"read_only":true,"mutating":["write-file"]}'
```

**Optional arguments:**

- `--input` (json) — JSON object with startup_timeout_ms, call_timeout_ms, read_only, mutating and approval; explicit flags win
- `--startup_timeout_ms` (string) — Startup timeout in milliseconds; refused when zero
- `--call_timeout_ms` (string) — Per-call timeout in milliseconds; refused when zero
- `--read_only` (bool) — Read-only mode; omitted defaults to read-only (default: false)
- `--mutating` (json) — Mutating tool names as a JSON array of strings
- `--approval` (string) — Approval: read-only or writes; required for a writable policy

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TOKEN-BUDGET

### `memnoth token-budget`

Token-budget receipt over estimator, text and ceiling JSON: the one estimator is stamped on every receipt and an override may only tighten the ceiling, never raise it

**Examples:**

```bash
memnoth token-budget '{"estimator_id":"chars-div-4-v1","text":"abcd","ceiling":100}'
```

**Optional arguments:**

- `--input` (json) — JSON object with estimator_id, text and ceiling, plus optional override_ceiling and env_floor
- `--estimator_id` (string) — Estimator id; wins over input.estimator_id
- `--text` (string) — Text to estimate; wins over input.text
- `--ceiling` (integer) — Token ceiling; wins over input.ceiling

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TOLL-REFUSAL

### `memnoth toll-refusal`

Written toll-refusal policy over requests JSON: a written refusal forces every request onto the local lane, and each decision names its reason; no charge amounts are modelled

**Examples:**

```bash
memnoth toll-refusal '{"requests":[{"lane":"hosted"}],"toll_refused_in_writing":true}'
```

**Required arguments:**

- `--input` (json) — JSON object with a requests array of {lane} rows (local or hosted) and toll_refused_in_writing; an unknown lane fails closed

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TOOL-BROWSER

### `memnoth tool-browser`

Tool-browser completeness over one tools JSON argument: a tool is callable only when advertised and complete (title, output schema, at least four hints); spawning a hidden tool is a violation

**Examples:**

```bash
memnoth tool-browser '{"tools":[{"name":"search","title":"Search","has_output_schema":true,"hints":["a","b","c","d"],"advertised":true,"spawned":false}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a tools array of {name, title, has_output_schema, hints, advertised, spawned} rows

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TOOL-CHAOS

### `memnoth tool-chaos`

Inject named tool faults and name any governance invariant breach

One JSON value naming the fault kinds to inject: a kind string, a faults array of strings (numbered fault kinds, descriptive aliases, or a -bypass variant modelling an absent guard), or a bare array of kind strings. Returns the containment receipt naming every breach. No tool, model or network is involved.

**Examples:**

```bash
memnoth tool-chaos '{"faults":["F1","F4-bypass"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a kind string or a faults array of fault kinds

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TOOL-CLASS

### `memnoth tool-class`

Tool classification over tool/elevated JSON: one table decides read, write or destructive, an unlisted destructive shape escalates, and a destructive tool is unreachable without elevation

**Examples:**

```bash
memnoth tool-class '{"tool":"delete_file","elevated":false}'
```

**Required arguments:**

- `--input` (json) — JSON object with a tool string (or tools array, or class string) and an optional elevated boolean

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TOOL-DISCOVERY

### `memnoth tool-discovery`

Tool discovery over tools and query JSON: tools matching every query term load their schema, the rest stay deferred; saved_bytes is the deferred schema total computed from the inputs

**Examples:**

```bash
memnoth tool-discovery '{"tools":[{"name":"search_files","schema_bytes":1200},{"name":"run_command","schema_bytes":800}],"query":"search"}'
```

**Required arguments:**

- `--input` (json) — JSON object with a tools array of {name, schema_bytes} objects and an optional query string; an empty query loads nothing

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TOOL-FILTERING

### `memnoth tool-filtering`

Filter host tools by intersection only over one JSON argument: admitted and profile narrow, deny removes, widening refused

**Examples:**

```bash
memnoth tool-filtering '{"admitted":["a","b"],"profile":["a"],"deny":[],"requested":["b"]}'
```

**Required arguments:**

- `--input` (json) — JSON object: admitted, profile, deny and requested string lists

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TOOL-GENOME

### `memnoth tool-genome`

Tool genome fingerprint over one JSON argument: name plus schema, drift blocked

**Examples:**

```bash
memnoth tool-genome '{"name":"notes","schema":"{...}"}'
```

**Required arguments:**

- `--input` (json) — JSON object: name and schema strings, plus optional observed

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TOOL-NEGOTIATION

### `memnoth tool-negotiation`

Agent-tool negotiation over one JSON argument: tier plus needed, tier 3 never leased downward

**Examples:**

```bash
memnoth tool-negotiation '{"tier":2,"needed":1}'
```

**Required arguments:**

- `--input` (json) — JSON object: integer tier and needed fields

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TOOL-REPAIR

### `memnoth tool-repair`

Autonomous tool repair over one JSON argument: broken plus candidate in, canary-verified receipt out; installs nothing

**Examples:**

```bash
memnoth tool-repair '{"broken":"readFile(path)","candidate":"readFile(filePath)"}'
```

**Required arguments:**

- `--input` (json) — JSON object with broken and candidate definitions, a bare proposal, or a {proposal, canary, approve} envelope

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TOOL-ROAMING

### `memnoth tool-roaming`

Reconcile per-host tool counts into one ledger: offered must equal served + blocked + skipped, or it fails closed naming the host

**Examples:**

```bash
memnoth tool-roaming --hosts '[{"host":"terminal","offered":4,"served":2,"blocked":1,"skipped":1}]'
```

**Optional arguments:**

- `--hosts` (json) — Per-host counts JSON: an array of {host, offered, served, blocked, skipped} objects, a host-to-counts map, or an object with a hosts array; explicit --hosts wins over --input
- `--input` (json) — Whole call as one JSON object with a hosts array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TRANSCRIPT-FIND

### `memnoth transcript-find`

Transcript find over lines, needle and seen JSON: every matching line by index, the next match wrapping to the first, and whether anything sits below the seen mark

**Examples:**

```bash
memnoth transcript-find --lines '["opening line","an alpha hit"]' --needle alpha --seen 1
```

**Optional arguments:**

- `--input` (json) — JSON object with lines array, needle string, and optional seen and after counts
- `--lines` (json) — Transcript lines as a JSON array of strings; wins over input.lines
- `--needle` (string) — Case-sensitive needle to search the lines for; wins over input.needle
- `--seen` (integer) — Lines already seen; omitted defaults to the full line count
- `--after` (integer) — Line index to step the next match strictly past; wraps to the first match

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TRANSCRIPT-VISIBILITY

### `memnoth transcript-visibility`

Transcript visibility narrowing over one JSON argument: a named viewer sees only transcripts whose allowed_viewers names it, with every decision recorded in an audit row

**Examples:**

```bash
memnoth transcript-visibility '{"viewer":"alice","transcripts":[{"id":"t1","allowed_viewers":["alice"]}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a viewer string and a transcripts array of {id, allowed_viewers} rows

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TRUST

### `memnoth trust`

Trust: list trusted folders, or forget one

**Examples:**

```bash
memnoth trust list
```

**Optional arguments:**

- `--action` (string) — Subcommand: list or forget <path>

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TRUST-OPS

### `memnoth trust-ops`

Trust operations readiness over one controls JSON argument: a control is covered only with a non-blank evidence pointer, every gap is named by id, and covered + missing always equals the total supplied

**Examples:**

```bash
memnoth trust-ops '{"controls":[{"id":"soc2-readiness","evidence":"evidence/soc2-report","reviewed_at_ms":1000}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a controls array of {id, evidence, reviewed_at_ms} rows, or the bare controls array

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TWIN-RECEIPT-PARITY

### `memnoth twin-receipt-parity`

Cross-editor twin parity: receipts must be byte-identical across at least two distinct editors

**Examples:**

```bash
memnoth twin-receipt-parity '{"receipts":[["editor-a","same"],["editor-b","same"]]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a receipts array of [editor, receipt] pairs (or {editor, receipt} rows), or a bare array of the same

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TWIN-RECONCILE-GATE

### `memnoth twin-reconcile-gate`

Codebase digital-twin missed-event gate over one JSON argument: a swept hash snapshot decides whether the twin may claim verified, naming every missed path on a downgrade

**Examples:**

```bash
memnoth twin-reconcile-gate '{"pinned_root":"h1","root_match":true,"observed":{"a":"p1"},"swept":{"a":"p1"}}'
```

**Required arguments:**

- `--input` (json) — JSON object with a pinned_root string, a root_match boolean, observed and swept path-to-hash objects and an optional truncated flag

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## UI

### `memnoth set-theme`

Set UI theme

**Examples:**

```bash
memnoth set-theme catppuccin-mocha
```

```bash
memnoth set-theme high-contrast
```

**Required arguments:**

- `--theme` (enum) — Palette id or label (see /theme); aliases: default, high-contrast, no-color

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth set-screen-reader`

Set screen reader mode

**Examples:**

```bash
memnoth set-screen-reader plain
```

**Required arguments:**

- `--mode` (enum) — Mode: off or plain

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## UNDO

### `memnoth undo`

Undo the last turn (conversation only)

**Examples:**

```bash
memnoth undo
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## UPDATE-POLICY

### `memnoth update-policy`

Release-update policy over one policy and available JSON argument: a pinned available version installs, auto-apply off reports only, otherwise the latest installs

**Examples:**

```bash
memnoth update-policy '{"auto_apply":false,"pinned":"0.2.0","channel":"stable","available":["0.2.0","0.3.0"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with an available array of version strings, plus optional auto_apply, pinned and channel

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## USAGE-ANALYTICS

### `memnoth usage-analytics`

Rank context sources from one offer JSON argument: offered partitions into shown and skipped, with no identity fields

**Examples:**

```bash
memnoth usage-analytics '{"offered":12,"shown":5,"skipped":7}'
```

**Required arguments:**

- `--input` (json) — JSON object with integer offered, shown and skipped counts, nested under offer or flat

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## V2-FIELDS

### `memnoth v2-fields`

Post-write V2 fields over one fields JSON object: timeout, protocol, cwd, disabled and env refs as key=value lines; secret-looking env keys must carry env refs

**Examples:**

```bash
memnoth v2-fields '{"timeout_ms":1500,"protocol":"stdio","cwd":"/work","env_refs":["API_KEY={env:MN_API_KEY}"]}'
```

**Required arguments:**

- `--fields` (json) — Fields JSON object with timeout_ms, protocol, cwd, disabled array and env_refs

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## VAULT

### `memnoth vault init`

Create the vault (idempotent; safe to run once per machine)

**Examples:**

```bash
memnoth vault init
```

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth vault status`

What the vault holds now: namespaces, counts, path, size

**Examples:**

```bash
memnoth vault status
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth vault remember`

Record a fact, decision, lesson, gotcha, or correction

**Examples:**

```bash
memnoth vault remember PaymentRetrier --kind decision --confidence 0.9 -- retries capped at 3
```

**Required arguments:**

- `--name` (string) — Entity the fact is about
- `--text` (array) — The fact itself

**Optional arguments:**

- `--kind` (enum) — Observation kind (default: "fact")
- `--confidence` (string) — Confidence, 0.0–1.0 (default: "0.9")
- `--entity_kind` (string) — Entity kind when created (default: "concept")

**Overlay:** `Confirm` | **Danger:** `LocalWrite` | **Auth:** `Session`

---

### `memnoth vault recall`

Search the vault (FTS + graph, temporal windows understood)

**Examples:**

```bash
memnoth vault recall retries --limit 20
```

**Required arguments:**

- `--query` (string) — What to look for

**Optional arguments:**

- `--limit` (integer) — How many entities to return (default: 10)
- `--at` (string) — Answer as of this instant instead of now (default: "")

**Overlay:** `Picker` | **Danger:** `Safe` | **Auth:** `Session`

---

### `memnoth vault asof`

What the vault believed at an instant

**Examples:**

```bash
memnoth vault asof --at 2026-09-01
```

**Optional arguments:**

- `--at` (string) — The instant to reconstruct (RFC 3339, date, or epoch ms) (default: "")
- `--name` (string) — Restrict to one entity (default: "")
- `--limit` (integer) — Maximum entities when no --name (default: 200)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Session`

---

### `memnoth vault history`

Every version of one entity, with the reasons they changed

**Examples:**

```bash
memnoth vault history auth
```

**Required arguments:**

- `--name` (string) — Entity name

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Session`

---

### `memnoth vault contradictions`

Beliefs explicitly contradicted, both sources kept

**Examples:**

```bash
memnoth vault contradictions
```

```bash
memnoth vault contradictions --name auth
```

**Optional arguments:**

- `--name` (string) — Restrict to one entity (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Session`

---

## VAULT-INHERITANCE

### `memnoth vault-inheritance`

Vault inheritance over one JSON argument: a transfer takes effect only after its 30-day grace period and never when vetoed; a refusal is a receipt naming the reason

**Examples:**

```bash
memnoth vault-inheritance '{"transfer":{"from":"owner","to":"heir","at_ms":1000,"vetoed":false},"now_ms":2592001000}'
```

**Required arguments:**

- `--input` (json) — JSON object with a transfer {from, to, at_ms, vetoed} or those fields flat, plus now_ms

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## VERIFIED-EXPIRY

### `memnoth verified-expiry`

Verified-fact expiry over one JSON argument: a fact and its current evidence

**Examples:**

```bash
memnoth verified-expiry '{"fact":{"id":"fact-7","evidence_hash":"sha256:aaa111","expires_at":1800000000000},"current_evidence_hash":"sha256:bbb222"}'
```

**Required arguments:**

- `--input` (json) — JSON object: fact (id, evidence_hash, expires_at) plus current_evidence_hash

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## VERSION-SKEW

### `memnoth version-skew`

Re-verify host registrations against current version and schema hashes over one JSON argument

**Examples:**

```bash
memnoth version-skew '{"registrations":[["claude","1.0","abc"]],"current":[["claude","1.0","abc"]]}'
```

**Required arguments:**

- `--input` (json) — JSON object: optional registrations and current arrays of {host, version, schema_hash} objects or [host, version, schema_hash] arrays

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## WATCHDOG

### `memnoth watchdog`

Propose-only watchdog evaluation of watch signals

Reads signals (and any existing proposal pool) from a JSON file, runs one evaluate-only sweep at the given precision floor, and returns the receipt. No proposal is accepted, dismissed or executed.

**Examples:**

```bash
memnoth watchdog --id vault-rot --precision-floor medium --input signals.json
```

**Optional arguments:**

- `--id` (string) — Identity of the watchdog contract being evaluated (default: "watchdog")
- `--precision_floor` (enum) — Precision bar for admitting a new proposal (default: "medium")
- `--input` (string) — JSON file with a signals array, or signals plus existing proposals (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## WATCHDOG-PROPOSALS

### `memnoth watchdog-proposals`

Propose-only watchdog proposals feed: signals and decisions fold into a precision/futility receipt; suspension is only suggested, never performed

**Examples:**

```bash
memnoth watchdog-proposals '{"signals":[{"id":"s1","kind":"k","confidence":900}],"decisions":[],"policy":{"min_confidence":500,"min_precision":700,"futility_streak":3}}'
```

**Required arguments:**

- `--input` (json) — JSON object with signals and decisions arrays and a policy object carrying min_confidence, min_precision and futility_streak

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## WHITE-LABEL

### `memnoth white-label`

White-label bundle gate over one JSON argument: positive spread and a bounded support load, with no amount embedded in the code

**Examples:**

```bash
memnoth white-label '{"revenue_micros":100,"cost_micros":50,"support_hours":1,"baseline_hours":2}'
```

**Required arguments:**

- `--input` (json) — JSON object with caller-supplied revenue_micros, cost_micros, support_hours and baseline_hours; an empty object kills by name

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## WIKI-CITATION-GATE

### `memnoth wiki-citation-gate`

Local wiki citation gate: a page enters the wiki only when every citation resolves to a committed file

**Examples:**

```bash
memnoth wiki-citation-gate '{"pages":[{"path":"docs/a.md","citations":["docs/b.md"]}],"committed_files":["docs/b.md"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a pages array of {path, citations} rows and a committed_files array; citations must resolve to committed files

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## WINDOWS-QUOTING

### `memnoth windows-quoting`

Quote a Windows command line and check its positional round trip from one JSON argument: paths with spaces survive quoting and splitting

**Examples:**

```bash
memnoth windows-quoting '{"action":"quote","args":["path with space"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with action (quote or roundtrip) and args, an array of strings

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## WORKSPACE-RESOLVER

### `memnoth workspace-resolver`

Resolve one host workspace root by fixed precedence over a JSON argument

**Examples:**

```bash
memnoth workspace-resolver '{"pin":"/repo","cwd":"/elsewhere"}'
```

**Required arguments:**

- `--input` (json) — JSON object: optional pin, project_dir, workspace_folder, roots and cwd signals

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## WORKTREE

### `memnoth worktree create`

Create a new worktree

**Examples:**

```bash
memnoth worktree create spike --branch spike
```

**Required arguments:**

- `--name` (string) — Worktree name (directory name under .memnoth/worktrees/)

**Optional arguments:**

- `--branch` (string) — Branch to create/check out in the worktree (default: "")
- `--base` (string) — Base branch/commit to create from (default: "HEAD")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth worktree list`

List all worktrees

**Examples:**

```bash
memnoth worktree list
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth worktree clean`

Remove a worktree

**Examples:**

```bash
memnoth worktree clean spike
```

**Required arguments:**

- `--name` (string) — Worktree name to remove

**Optional arguments:**

- `--force` (bool) — Force removal even with uncommitted changes (default: false)
- `--yes` (bool) — Answer yes without asking (default: false)
- `--dry_run` (bool) — Show what would be removed without removing anything (default: false)

**Overlay:** `Confirm` | **Danger:** `Destructive` | **Auth:** `None`

---

### `memnoth worktree finish`

End a run: clean its worktree on success, keep it on failure

**Examples:**

```bash
memnoth worktree finish run-42 --outcome failed
```

**Required arguments:**

- `--run_id` (string) — Run id (the worktree directory name)

**Optional arguments:**

- `--outcome` (string) — success or failed (default: "success")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth worktree diff`

Diff between worktrees

**Examples:**

```bash
memnoth worktree diff main spike
```

**Required arguments:**

- `--from` (string) — Source worktree/branch name

**Optional arguments:**

- `--to` (string) — Target worktree/branch name (default: "")
- `--paths` (string) — Paths to limit the diff to (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## WORKTREE-SPAWN

### `memnoth worktree-spawn`

Fleet worktree spawn over worker, path and create_ok JSON: a worker is claimed only when its worktree was really created; a refused spawn carries no claim id and names the failure

**Examples:**

```bash
memnoth worktree-spawn '{"worker":"worker-alpha","path":".memnoth/worktrees/worker-alpha","create_ok":true}'
```

**Required arguments:**

- `--input` (json) — JSON object with worker and path strings and a create_ok boolean; a missing create_ok fails closed to a refusal

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## WORLD-MODELS

### `memnoth world-models`

Rolling-origin world-model backtest over an observed history; nothing written

**Examples:**

```bash
memnoth world-models --observed '[[1,10],[2,20]]' --baseline 10
```

**Required arguments:**

- `--observed` (json) — JSON array of [origin, outcome] pairs, or origin/outcome objects
- `--baseline` (integer) — Fixed base rate to beat

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ZERO-CHARGE

### `memnoth zero-charge`

Zero-charge metering over one JSON argument: admitted charges, refused and discovery are free

**Examples:**

```bash
memnoth zero-charge '{"outcome":"refused"}'
```

**Required arguments:**

- `--input` (json) — JSON object with an outcome string: admitted, refused or discovery

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ZK-LANE-MATRIX

### `memnoth zk-lane-matrix`

Zero-knowledge lane claim matrix over one lanes JSON argument: a claimed-private lane in plaintext fails the claim and is named; unclaimed plaintext lanes do not vote

**Examples:**

```bash
memnoth zk-lane-matrix '{"lanes":[{"name":"vault","plaintext":false,"claimed_private":true}]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a lanes array of {name, plaintext, claimed_private} objects, or the bare lanes array; both booleans are required on every lane

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

