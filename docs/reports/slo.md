# Salsa's SLOs under failure

The chaos suite's kill -9 of each process (`docs/design/reliability-and-scale.md` §6), on one node (SQLite): `salsa-dev bench chaos` kills a session's adapter, the edge, the keys process, the dialer and the supervisor (salsa serve) in turn, under people's terminal sessions with every viewer attached, while a launch is begun every 250 ms. After the death of the keys process, the dialer and the supervisor (salsa serve) it starts salsa serve again, as the operator guide's systemd unit does (`RestartSec=1s`). Its doc comment (`crates/salsa-dev/src/bench/chaos.rs`) says how each figure is taken. The whole suite is the deep check `sandbox.chaos` (`just gate --all`), which holds each SLO below to its target.

This run: 2026-12-11 02:11 UTC, commit `5ca8f73b3318`, 10 sessions held, 7 CPUs, load 18.11, 14.36, 11.92; it took 13.4 s. Written by `salsa-dev bench chaos --json --report docs/reports/slo.md`.

## The SLOs

| SLO | Target | This run | Met |
|---|---|---|---|
| Salsa-caused terminations: sessions a failure ended outside its blast radius | 0 | 0 | yes |
| Resume success: the sessions each failure leaves standing that their own shell answered again | ≥ 0.999 | 1.0 | yes |
| Resume time, p95: from the kill until a viewer is attached again (each failure's worst) | ≤ 5000 ms | 242.5 ms | yes |
| Launch availability: from the kill until a launch begun after it succeeds (the worst failure) | ≤ 10000 ms | 1254.5 ms | yes |
| Recording RPO: how far what a person saw is ahead of what the recording holds, when a failure ends the session (the worst) | ≤ 1000 ms | 47.0 ms | yes |

Launches over the run: 41 of 54 succeeded; those that failed ended with:

- 12 × POST /api/v1/launches: connecting to 127.0.0.1:35689: Connection refused (os error 111)
- 1 × waiting for "salsa-test$": the server closed the connection (Some(1001), "server shutting down")

## Each failure

| kill -9 of | Ends (the operator guide) | Sessions | Ended | Outside the radius | Resumed after a break | Resume p95 | serve exited | serve back | Launch back | RPO |
|---|---|---|---|---|---|---|---|---|---|---|
| a session's adapter | its own session | 10 | 1 | 0 | 0 | – | – | – | 118.6 ms | 47.0 ms |
| the edge | no person's terminal | 10 | 0 | 0 | 10 | 242.5 ms | – | – | 620.5 ms | – |
| the keys process | every session (salsa serve exits) | 10 | 10 | 0 | 0 | – | 26.8 ms | 1055.8 ms | 1254.5 ms | 0.0 ms |
| the dialer | every session (salsa serve exits) | 10 | 10 | 0 | 0 | – | 26.1 ms | 1047.3 ms | 1082.1 ms | 0.0 ms |
| the supervisor (salsa serve) | every session | 10 | 10 | 0 | 0 | – | 11.2 ms | 1033.2 ms | 1202.5 ms | 23.0 ms |

## What this report doesn't cover yet

- **Kill p99** is the check `22.killperf`'s measure; an outage across nodes isn't measured here.
- **Terminations per session-hour** in production need the server's own counts (OpenTelemetry, §6's observability); this run counts each failure's.
- **Desktops and agents' sessions** in the population, and kill -9 of `salsa frame`, `salsa encode` and the GPU broker.
- **A full spool, S3 503s and clock skew.**
- **Initial floods.**
- **A reconnect storm of 1,000 sessions on a 16 vCPU / 64 GB machine.**
- **Fuzzing the rest of the parsers, and a standing campaign.**
