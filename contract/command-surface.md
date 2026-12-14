# Memnoth CLI Command Reference

Version: 0.2.8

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

## HOME

### `memnoth brief`

Session brief: primary action, pulse facts, quickstart

**Examples:**

```bash
memnoth brief
```

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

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
- `--expires-in-days` (integer) — Stop working after this many days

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
- `--local` (bool) — Register a local stdio server against this vault instead of the cloud endpoint (default: false)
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

## ONBOARDING

### `memnoth onboarding`

Replayable first-run onboarding card

**Examples:**

```bash
memnoth onboarding
```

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
- `--version` (string) — Specific version to install (e.g. 0.2.0) (default: "")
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

## PWD

### `memnoth pwd`

Print this session's working directory, its trust state, and the previous directory

**Examples:**

```bash
memnoth pwd
```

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

## TOOL-CHAOS

### `memnoth tool-chaos`

Inject named tool faults and name any governance invariant breach

One JSON value naming the fault kinds to inject: a kind string, a faults array of strings (F1..F6, descriptive aliases, or a -bypass variant modelling an absent guard), or a bare array of kind strings. Returns the containment receipt naming every breach. No tool, model or network is involved.

**Examples:**

```bash
memnoth tool-chaos '{"faults":["F1","F4-bypass"]}'
```

**Required arguments:**

- `--input` (json) — JSON object with a kind string or a faults array of fault kinds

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

## UI

### `memnoth set-theme`

Set UI theme

**Examples:**

```bash
memnoth set-theme high-contrast
```

**Required arguments:**

- `--theme` (enum) — Theme: default, high-contrast or no-color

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

