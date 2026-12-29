# Repository relief (RepoRelief)

This repository uses [RepoRelief](https://github.com/brunnojob/reporelief) (MIT) for an
advisory maintenance audit and a sticky pull-request upkeep comment. Both workflows are
pinned to RepoRelief v1.1.0, commit
`4a5c2e79672fcd17991ff5f3fbc0edaedf84a2a4`. They do not replace the existing Windows,
desktop-preview, or Baileys checks and do not block merges.

## Files

- [`.reporeliefrc.json`](../.reporeliefrc.json) configures the audit and PR scan.
  - `ignore` excludes build output (`target/**`, `desktop/target/**`) and mirrored
    third-party license texts (`docs/desktop-licenses/upstream/**`). `dist`,
    `node_modules`, and `vendor` are already ignored by RepoRelief.
  - `testPatterns` recognises the co-located Rust test files
    `desktop/src/**/*_tests.rs` and `desktop/src/backend/baileys/**/tests.rs`.
  - `severity` leaves every rule at its default priority. No rule is disabled.
  - The `$schema` URL points at the schema from the same pinned v1.1.0 commit that the
    workflows use, so editor validation matches the CLI version.
- [`.github/workflows/reporelief-audit.yml`](../.github/workflows/reporelief-audit.yml)
  runs on `pull_request` and `workflow_dispatch`. It checks out the repository with
  `contents: read`, `persist-credentials: false`, sets up Node 22, runs the RepoRelief
  audit action with `format: markdown`, and uploads the report as the
  `reporelief-maintenance-plan` artifact (14-day retention). There is no `fail-on`
  threshold, so the job is advisory.
- [`.github/workflows/pr-upkeep.yml`](../.github/workflows/pr-upkeep.yml) runs on
  `pull_request_target` with top-level `permissions: {}`.
  - The `scan` job has only `contents: read`. It checks out the trusted base commit
    (`github.event.pull_request.base.sha`) with full history, fetches
    `refs/pull/<number>/head` as Git objects without checking it out, verifies the head
    commit object exists, sets up Node 22, runs the pinned `pr-upkeep-scan` action, and
    uploads the JSON payload as the `reporelief-pr-comment` artifact (1-day retention).
  - The `comment` job waits for `scan` and has only `actions: read` and
    `pull-requests: write`. It downloads the payload and runs the pinned
    `pr-upkeep-comment` action with `github.token` to create or update one sticky
    comment (`<!-- reporelief:pr-upkeep -->`). It creates no comment when there are no
    new findings and no existing sticky comment.

## Pinned actions

All `uses:` references are pinned to full 40-character commit SHAs with version
comments. The SHAs were verified in their upstream repositories on 2026-12-28.

| Action | Version | Commit SHA |
| --- | --- | --- |
| `actions/checkout` | v6.1.0 | `d23441a48e516b6c34aea4fa41551a30e30af803` |
| `actions/setup-node` | v6.5.0 | `249970729cb0ef3589644e2896645e5dc5ba9c38` |
| `actions/upload-artifact` | v6.0.0 | `b7c566a772e6b6bfb58ed0dc250532a479d7789f` |
| `actions/download-artifact` | v8.0.2 | `9000827ccba6bdab643e8b6fd33ac0654aef8333` |
| `brunnojob/reporelief` (audit, scan, and comment actions) | v1.1.0 | `4a5c2e79672fcd17991ff5f3fbc0edaedf84a2a4` |

## Security notes

- `pull_request_target` grants the base repository's token and secrets. This workflow
  declares `permissions: {}` at the top level, references no secrets, does not check out
  the pull-request head, and runs no repository scripts or build commands. The scan job
  reads pull-request Git objects as data via `git fetch`, `git ls-tree`, and
  `git cat-file` through the pinned RepoRelief action.
- The scan job keeps checkout's read-only credentials persisted only so the explicit
  `git fetch` can read the pull-request ref. Only the generated JSON payload is uploaded
  as an artifact; the checkout directory is not uploaded. Checkout's post-job step
  removes the persisted credentials.
- Write permission (`pull-requests: write`) exists only in the `comment` job, which has
  no checkout step and only downloads the scan artifact and calls the GitHub API through
  the pinned action. The action identifies the sticky comment by marker and author.
- The PR scan reads `.reporeliefrc.json` from both the base and head revisions, as
  designed by RepoRelief. A pull request could therefore add ignore patterns or lower
  severities for its own advisory comment. Treat the comment as a hint; branch
  protection and review remain authoritative.
- Artifacts and local reports can contain repository paths and file details. Review
  reports before sharing them outside the repository.

## Local usage

Use Node 22 or newer. The npm package is not used; run the pinned checkout:

```powershell
git clone https://github.com/brunnojob/reporelief.git "$env:TEMP\reporelief"
git -C "$env:TEMP\reporelief" checkout --detach 4a5c2e79672fcd17991ff5f3fbc0edaedf84a2a4
node "$env:TEMP\reporelief\bin\reporelief.js" . --format table
node "$env:TEMP\reporelief\bin\reporelief.js" . --format markdown --output "$env:TEMP\reporelief-report.md"
node "$env:TEMP\reporelief\bin\reporelief.js" . --init-checklist --output "$env:TEMP\reporelief-checklist.md"
```

`--output` refuses to overwrite an existing file. Audit and checklist runs are
read-only; `--fix-links --write` is the only mode that edits existing repository files
and is not part of automation.

## Baseline findings (v1.1.0)

A local audit of the working tree on 2026-12-28 with `.reporeliefrc.json` found no
broken local links, broken heading anchors, or missing documentation/CI/licence/community
basics. The advisory findings were:

- 137 `size` medium findings for source modules over 400 lines (for example
  `desktop/src/calls.rs`, `desktop/src/model.rs`, and `desktop/src/archive.rs`).
- One `tests.mapping` medium finding listing 242 source files without same-named test
  files. RepoRelief v1.1.0 uses filename and directory heuristics only; it cannot see
  Rust inline `#[cfg(test)]` tests or bridge feature-level tests, so treat this as a
  heuristic review prompt rather than missing coverage.
- Low findings: `docs/desktop-qa.md` has no inbound link; `docs/REPOSITORY-RELIEF.md`
  is now linked from `README.md` and `docs/release-process.md`; `bridge/package.json`
  has no `lint` script; there is no root or `.github/CODE_OF_CONDUCT.md`.

v1.1.0 supports 18 rule families and does not include the newer `docs.local-paths`,
`files.*`, or JSON/fence rules shown on RepoRelief's main branch. Review a newer
RepoRelief revision before upgrading the pins.
