# Reports: what was measured

Each report here is a measurement of Salsa that names its date, its machine and its method. Where
a tool in this repository makes the report, the report says which, so you can run it again.

| Report | What it answers | Made by |
|---|---|---|
| [The benchmark beside Apache Guacamole](bench.md) | How Salsa and Guacamole 1.6 compare on the same SSH, VNC and RDP targets, over six shaped network links: time to a first picture, key to picture, bandwidth, motion, sharpness, outages, server and browser cost | [`bench/`](../../bench/README.md), rerun weekly on a GitHub runner |
| [Salsa at scale](scale.md) | What 5,000 computers, 2,000 live sessions and 1,000 agent runs cost, on one machine and on a cluster in a lab | `just scale` (`checks/scale/bar.py`) |
| [Service levels under failure](slo.md) | What a `kill -9` of each of Salsa's processes ends, and how fast sessions and launches come back | `salsa-dev bench chaos`, run daily |
| [The app in real browsers](browser-matrix.md) | Which browsers the app was walked in (Chrome, Edge, Firefox, Safari), and the path each session took | `tools/walk/walk` |
| [Guacamole's encrypted JSON at both products](guacamole-json.md) | Whether an application that signs its users in to Guacamole with `guacamole-auth-json` can post the same blobs to Salsa | A lab pair of both products |
| [Agents on real tasks](yardstick.md) | What real models did when given office work through Salsa, and what went wrong | `tools/harness/office-tasks` and the browser tests of the long task |

[Salsa against Guacamole 1.6, feature by feature](../guacamole-parity.md) is the comparison of what
each product has, row by row.

## The data

Each report's numbers come from a record that a tool wrote; where the page is written from its
record, a check fails when the two disagree. The published benchmark run is
[`bench/results/latest.json`](../../bench/results/latest.json). The other records are the JSON
files of this directory, among them the records behind tables on other pages (the tested RDP hosts
and MCP clients, GPU encoding). They are data for the tools and the checks, not pages to read.
