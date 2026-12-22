# Recorded changes for the pins rules

Each directory here is one real change to Salsa that broke a check on main without editing it,
recorded when the change merged: what `e2e_pins.py` and `deep_pins.py` were given of it, as files.
`test_e2e_pins.py` and `test_deep_pins.py` (their `Recorded` classes) give the same to the rules
and assert that they pick the test or the gate line that failed. Nothing here needs git's history.

A directory is named for what the change did. Every text file but a diff ends in `.txt` after its
own name, so that no tool takes it for a spec, a script or a source of this repository.

## `e2e/CASE/`: what `e2e_pins.select` reads

- `change.diff`: the change's diff (`git diff -U3`), cut to the files whose hunks the rules need
  for the picks below. Absent when they need none (the `pictures` and `operations` rules read the
  change's paths and the API, not its hunks).
- `changed.txt`: the paths the change touched, one a line: all of them but its documents
  (`docs/`), its planning records and its lab tooling, which no rule here picks by and the diff
  leaves out too.
- `specs/NAME.spec.ts.txt`: `web/tests/e2e/NAME.spec.ts` as it was after the change: only the
  spec files the test asserts on, none of which the change edited. (In
  `user-removal-answers-200-not-204` the change fixed the spec, so the spec is as it was before
  the change, and `changed.txt` leaves it out.)
- `sources/PATH.txt`: a changed source as it was after the change, which the `keyboard` rule
  reads for the test ids beside a control: the lines the diff shows and the lines of the test ids
  the rule needs, at their numbers, the other lines blank.
- `openapi-before.json`, `openapi-after.json`: `api/openapi.json` before and after the change,
  cut to the paths whose operations' answers it alters (`e2e_pins.altered` says the same of the
  pair as of the whole files). Absent when the change leaves the API alone or alters no answer.
- `still-in.json`: each string the `gone` rule asked about, and whether a product source still
  had it. No case here asked, so none has the file; a string asked about now fails the test.

## `deep/CASE/`: what `deep_pins.select` reads

- `change.diff`: the change's diff of `crates`, `web` and `api/openapi.json`, cut to the files
  whose hunks the rules read.
- `before/PATH.txt`, `after/PATH.txt`: those files before and after the change: the lines the
  diff shows and the lines around them that the `shape` rule needs to find a field's struct or a
  key's object, at their numbers, the other lines blank.
- `lines.json`: the deep gate lines the selection depends on, each with its command's words: the
  line that failed, and those whose scripts pin the same names (they count towards how rare a
  name is, and compete under the cap).
- `scripts/PATH.txt`: those lines' scripts, whole, as they were before the change.

## What was cut, and what holds

Each cut was made by a rule and checked: with the cut files the rules give exactly the picks
(test or line, and reason) that they gave with the whole change, for the spec files kept (e2e) or
for every deep line (deep). Comments that named records this repository doesn't hold were cut, the same in a diff and in
its before and after. Nothing else was edited by hand, and a fixture is not to be: a rule
that changes should still pick these.
