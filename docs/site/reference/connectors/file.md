---
title: File
description: Ports, terminal outcomes, settings and qualification evidence for the File connector.
order: 1
---

`std/file@1`. One file operation per Call. `read` publishes complete bytes; `replace` stages and atomically replaces one file. Directory operations are outside this Contract.

## Declaration

This declaration comes from `examples/file-pipeline.rkg`. Place the Connector in a Graph
and wire its ports; the excerpt alone is not an App. Its App input is
`string`: each producer of `read_file.in` must supply a string for the
plain `data as string` in the path setting to be safe.

```rkg
connector read_file : File {
  mode = read
  path = data as string
  max_read = "64KiB"
  timeout = duration("2s")
}
```

The [contract index](../contracts.md) explains shared settings, build features
and the distinction between a Contract, a Lab model and an installed Driver.

Selector: `mode` is required.

Calls on one instance are serialized; [queue time counts toward `timeout`](../execution.md#instances-own-state-not-threads).
All File Connectors and their instances in one hosted App share a single
pool of up to eight workers. Eight blocked operations can therefore delay
every File Connector in that App.
When none is available, the same Call waits. No file operation has started,
and the Driver does not report `IoFailed`. Set a timeout to bound the wait.
Cancellation cannot interrupt every filesystem call: a blocked worker stays
occupied until it returns. On Unix a named pipe needs no writer to return
`NotAFile`.

Set `RUST_LOG=rastok::file=info` for the hosted CLI. A full pool reports
`rastok.file.saturated`; a refused thread start reports
`rastok.file.spawn_refused`. Repeated refusals for the same reason are
silent until a worker accepts a job. That handoff reports
`rastok.file.handoff_resumed`. It does not mean the queue is empty:
the next Call can immediately encounter a full pool again.

| Mode | Driver direction | Exchange | Lab model | Installed in this binary |
|---|---|---|---|---|
| `read` | outbound | call | `lab-call` | `file` |
| `replace` | outbound | call | `lab-call` | `file` |

## Ports and completion

| Mode | Port | Direction | Type rule |
|---|---|---|---|
| read | `in` | input | `variant` |
| read, replace | `out` | output | `array<byte>` |
| read, replace | `exit` | output | FileExit, below |
| replace | `in` | input | `array<byte>` |

| Mode | Output cardinality |
|---|---|
| read | `out`: exactly one on `Completed`; exactly one final `exit` per Call |
| replace | `out`: never; exactly one final `exit` per Call |

## Exit union

| Case | Payload | Call visibility |
|---|---|---|
| `AtomicReplaceUnavailable` | Empty | before_effect |
| `Completed` | Empty | after_effect |
| `InvalidPath` | Empty | before_effect |
| `IoFailed` | Empty | outcome_unknown |
| `NotAFile` | Empty | before_effect |
| `NotFound` | Empty | before_effect |
| `OutcomeUnknown` | Empty | outcome_unknown |
| `PermissionDenied` | Empty | before_effect |
| `ReadLimitExceeded` | `{ limit: ulong }` | after_effect |
| `TimeoutExpired` | Empty | outcome_unknown |

## Settings

| Mode | Setting | Domain | Presence / default | Latest phase |
|---|---|---|---|---|
| read, replace | `path` | `string` | required | invocation |
| read, replace | `idempotent` | `bool` | `true` | plan |
| read, replace | `behavior` | `deterministic` | `deterministic` | plan |
| read, replace | `timeout` | `duration` | optional | instance |
| read | `max_read` | `ByteSize` | `"8MiB"` | plan |

File paths are logical paths relative to the deployment root. A replacement has no truncate fallback and makes no crash-durability promise. The checker fixes File repetition to idempotent and behavior to deterministic.

## Qualification inventory

`read`: fixture `crates/rastok/tests/conformance_file.rs`. Cases without a portable forced fixture: `PermissionDenied`, `AtomicReplaceUnavailable`, `IoFailed`, `TimeoutExpired`, `OutcomeUnknown`. Related tests: `crates/rastok/tests/file_connector.rs`.

`replace`: No dedicated full-Contract fixture is declared. Related tests: `crates/rastok/tests/file_connector.rs`.
