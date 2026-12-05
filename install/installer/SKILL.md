---
name: switch-ios-installer
description: "Inspect Switch SD cards, plan/verify iPadOS installs, resume journals, and co-drive GUI/TUI sessions."
---

# switch-ios-installer

`switch-ios-installer` partitions and installs iPadOS onto Nintendo Switch microSD cards or local disk images. The same
binary provides a desktop GUI, a terminal TUI, and a scriptable CLI.

## Locating or installing the binary

Check whether `switch-ios-installer` is on `PATH` and verify its version first:

```sh
BIN="$(command -v switch-ios-installer)"
"$BIN" version --json
"$BIN" doctor --json
```

When no binary is installed, download the prebuilt asset matching the host OS and CPU from the official GitHub releases
at `https://github.com/brunostjohn/ios-on-switch-lmao/releases/latest` (named
`ios-on-switch-lmao-<version>-installer-<os>-<arch>` alongside `SHA256SUMS`), verify its SHA-256 digest, place it in a
user-writable directory such as `~/.local/bin`, make it executable, and pin its absolute path in every follow-up
command. Never overwrite an existing copy silently or write to system directories without asking the user.

Use the exact binary path (`$BIN`) for every call. Error responses preserve the invoked path in `error.next_commands`.

## Output contract and exit codes

When stdout is not a TTY, or when `--json` or `--output json` is passed, every command writes one JSON document to
stdout and keeps progress logs on stderr:

```json
{
  "ok": true,
  "data": {},
  "error": null,
  "meta": {
    "version": "0.1.0",
    "schema_version": 1,
    "command": "cards list",
    "duration_ms": 12,
    "dry_run": false,
    "mock": false,
    "session_id": null,
    "revision": null
  }
}
```

Check the exit code or `ok` to judge success, never whether stdout is non-empty. On failure, `ok` is `false`, `data` is
`null`, and `error` contains `code`, `message`, `hint`, `retryable`, `context`, and concrete `next_commands`.

| Exit code | Meaning |
| --- | --- |
| 0 | Success |
| 1 | General runtime failure |
| 2 | Usage, argument, or unsafe path error |
| 3 | Card, build, session, or file not found |
| 4 | Missing confirmation, elevation required, or safety gate refusal |
| 5 | Conflict: `plan_hash` drift, `revision_conflict`, pending journal, or invalid state |
| 6 | Retryable network, timeout, or transient I/O error |
| 7 | Cancelled before completion |

Global flags work on every subcommand: `--json`, `--output <auto|human|json>`, `--quiet`, `--no-color`,
`--fields <f1,f2,...>`, `--limit <n>`, `--dry-run`, `--verbose`, and `--mock` (dev builds only).

Environment variables recognized by the CLI: `SWITCH_INSTALLER_OUTPUT`, `SWITCH_INSTALLER_HEADLESS`,
`SWITCH_INSTALLER_RUNTIME_DIR`, and `NO_COLOR`.

## Discovery (read-only)

Run these commands freely before making changes:

```sh
"$BIN" describe --json
"$BIN" doctor --json
"$BIN" cards list --json --fields id,name,capacity_bytes,has_hekate,slot
"$BIN" cards inspect disk4 --json
"$BIN" builds list --json --fields id,label,product,min_partition_bytes
```

Pass `--catalog <path>` and `--offline` to `doctor` or `builds list` when working offline.

## Two-step disk write workflow

Disk writes (`install`, `partition`, `resume`) overwrite sectors on the target card or image. Always plan first, review
`plan.warnings`, rehearse with `--dry-run`, and pass both `--confirm-device` and `--plan-hash` on the real write.

Compute the plan first and record `plan.plan_hash` and `card.id`:

```sh
"$BIN" plan --mode partition-and-install --card disk4 --build 24B119 --ios-size 64G --json
```

Rehearse with `--dry-run` (same output schema as real execution, zero writes):

```sh
"$BIN" install --mode partition-and-install --card disk4 --build 24B119 --ios-size 64G \
  --plan-hash <plan_hash> --dry-run --json
```

Run the write after explicit confirmation from the user. Pass `--stream` for live NDJSON progress events, or
`--wait=false` to start a detached background session and poll with `status` or `wait`:

```sh
"$BIN" install --mode partition-and-install --card disk4 --build 24B119 --ios-size 64G \
  --confirm-device disk4 --plan-hash <plan_hash> --yes --stream
```

Detached execution:

```sh
"$BIN" install --mode partition-and-install --card disk4 --build 24B119 --ios-size 64G \
  --confirm-device disk4 --plan-hash <plan_hash> --yes --wait=false --json
"$BIN" wait --session <session_id> --timeout 600 --json
```

If `install` exits with code `5` (`plan_drift`), re-read the fresh plan in `error.context.plan` and confirm the updated
`plan_hash` before retrying. On Windows, writing a physical microSD card requires an elevated Administrator terminal;
read-only inspection and `--image` targets work without elevation.

## Co-driving a live GUI or TUI session

Running `gui` or `tui` binds a local IPC server so an agent and a human can share one session. Every mutation uses
optimistic concurrency (`--expected-revision`) and returns the full updated snapshot and new `revision`.

```sh
"$BIN" session list --json
"$BIN" session status --session <session_id> --json
"$BIN" session set --session <session_id> --expected-revision 1 \
  --model oled --hardmod yes --card disk4 --mode partition-and-install --build 24B119 --ios-size 64G --json
"$BIN" session start --session <session_id> --expected-revision 7 \
  --confirm-device disk4 --plan-hash <plan_hash> --dry-run --json
"$BIN" session start --session <session_id> --expected-revision 7 \
  --confirm-device disk4 --plan-hash <plan_hash> --json
"$BIN" session watch --session <session_id> --until-done
```

If `session set` or `session start` exits with code `5` (`revision_conflict`), the human updated the UI concurrently.
Read `session status --session <session_id> --json` and retry with the latest `revision`. Use `session cancel` to abort
before card writes begin.

## Recovery and verification

If `cards inspect` or `install` reports `pending_journal` (exit code `5`), resume the interrupted partition journal
before installing:

```sh
"$BIN" plan --card disk4 --resume --json
"$BIN" resume --card disk4 --confirm-device disk4 --plan-hash <plan_hash> --yes --json
```

After installation finishes (when the card is still attached via `--no-eject`, or on a disk image), verify the APFS
volumes and staged directories read-only:

```sh
"$BIN" verify disk4 --json
```

## Explicit updates

Updates never run automatically. Check or apply explicitly:

```sh
"$BIN" update --check --json
"$BIN" update --apply --dry-run --json
"$BIN" update --apply --json
```
