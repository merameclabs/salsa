"""stability.py's own tests: what counts as breaking in a package's
API report and in the contract, the version rule, and, on a copy of this tree's own files, the
check failing on a removed export and on a removed operation until the version says so.

    python3 -m unittest discover -s checks/embed -p 'test_stability.py'
"""

from __future__ import annotations

import copy
import json
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import stability  # noqa: E402

REPO = HERE.parents[1]


def report(files: dict[str, str], package: str = "@salsa/elements", version: str = "1.4.0") -> str:
    text = f"// The public API of {package} {version}: tsc's declarations of src/index.ts and every module they reach.\n"
    for name, body in files.items():
        text += f"\n// src/{name}\n{body}"
    return text


ENTRY = {"@salsa/elements": "index.d.ts"}
BASE = {
    "index.d.ts": """import { type Ticket } from '@salsa/client';
export * from './lists.ts';
export { type Run, RUN_ENDED, SalsaAgentElement, watch } from './agent.ts';
/** The events. */
export interface SalsaAgentElementEventMap {
    'salsa-run': CustomEvent<Run>;
}
export declare function mint(target: string): Promise<Ticket>;
declare global {
    interface HTMLElementTagNameMap {
        'salsa-agent': SalsaAgentElement;
    }
}
""",
    "agent.d.ts": """import { type Run } from './model.ts';
export { type Run, RUN_ENDED } from './model.ts';
declare abstract class Base extends HTMLElement {
    #private;
    /** The target. */
    get target(): string;
    set target(value: string);
    close(): void;
}
export declare class SalsaAgentElement extends Base {
    #private;
    static get observedAttributes(): string[];
    constructor();
    private secret;
    /** The run it follows; a `}` or a ; in a comment doesn't end it. */
    get current(): Run | null;
    start(task: string): Promise<Run>;
    start(task: string, options: Options): Promise<Run>;
}
/** How a run starts: not exported by the entry, and a host's code is typed by it all the same. */
export interface Options {
    readonly provider?: string;
}
export declare function watch(run: Run): string | null;
""",
    "model.d.ts": """/** A run. */
export interface Run {
    readonly id: string;
    readonly state: 'running' | 'done';
    readonly note?: string;
}
export declare const RUN_ENDED: readonly string[];
""",
    "lists.d.ts": """export type Source = (query: {
    readonly q: string;
}, signal: AbortSignal) => Promise<readonly string[]>;
export declare class SalsaTargetsElement extends HTMLElement {
    get source(): Source | null;
    set source(value: Source | null);
}
""",
}


def found(old: dict[str, str], new: dict[str, str], entries: dict[str, str] = ENTRY) -> list[stability.Finding]:
    was = stability.surface(stability.Report(report(old), "old"), entries)
    now = stability.surface(stability.Report(report(new), "new"), entries)
    return stability.compare_packages(was, now)


def edited(file: str, old: str, new: str, base: dict[str, str] = BASE) -> dict[str, str]:
    assert old in base[file], old
    return {**base, file: base[file].replace(old, new)}


def texts(findings: list[stability.Finding], kind: str) -> list[str]:
    return [f.text for f in findings if f.kind == kind]


class Packages(unittest.TestCase):
    def test_the_surface_is_the_entries_exports_their_members_what_they_name_and_the_tags(self) -> None:
        items = stability.surface(stability.Report(report(BASE), "r"), ENTRY)
        for key in (
            "@salsa/elements: SalsaAgentElement", "@salsa/elements: SalsaAgentElement.current", "@salsa/elements: SalsaAgentElement.start",
            "@salsa/elements: SalsaAgentElement.target", "@salsa/elements: SalsaAgentElement.close",  # its base's
            "@salsa/elements: SalsaAgentElement.static observedAttributes", "@salsa/elements: SalsaAgentElement.constructor",
            "@salsa/elements: Run.id", "@salsa/elements: RUN_ENDED", "@salsa/elements: watch", "@salsa/elements: mint",
            "@salsa/elements: Source", "@salsa/elements: SalsaTargetsElement.source",  # through export *
            "@salsa/elements: SalsaAgentElementEventMap.salsa-run",
            "@salsa/elements, named by its exports: Options.provider", "@salsa/elements, named by its exports: Base.close",
            "@salsa/elements, the page's HTMLElementTagNameMap: salsa-agent",
        ):
            self.assertIn(key, items)
        self.assertFalse([k for k in items if "secret" in k or "#private" in k], "private members aren't a host's")
        self.assertEqual(items["@salsa/elements: SalsaAgentElement.start"].text,
                         "start(task: string): Promise<Run>; start(task: string, options: Options): Promise<Run>")
        self.assertEqual(items["@salsa/elements: SalsaAgentElement.target"].text, "get target(): string; set target(value: string)")
        self.assertTrue(items["@salsa/elements: Run.note"].optional)
        self.assertFalse(items["@salsa/elements: Run.id"].optional)

    def test_nothing_differs_when_only_comments_layout_or_a_declarations_file_change(self) -> None:
        self.assertEqual(found(BASE, BASE), [])
        self.assertEqual(found(BASE, edited("model.d.ts", "/** A run. */", "/** A run, as `run_get` answers it;\n * with more words. */")), [])
        self.assertEqual(found(BASE, edited("model.d.ts", "    readonly id: string;", "  readonly   id:\n string;")), [])
        # Run moves from model.d.ts to agent.d.ts, and the close() of the base into the class.
        moved = dict(BASE)
        moved["model.d.ts"] = "export declare const RUN_ENDED: readonly string[];\n"
        moved["agent.d.ts"] = BASE["agent.d.ts"].replace("import { type Run } from './model.ts';\nexport { type Run, RUN_ENDED } from './model.ts';",
                                                         "export { RUN_ENDED } from './model.ts';\nexport interface Run {\n    readonly id: string;\n    readonly state: 'running' | 'done';\n    readonly note?: string;\n}")
        self.assertEqual(found(BASE, moved), [])

    def test_a_removed_export_is_breaking(self) -> None:
        got = found(BASE, edited("index.d.ts", "export { type Run, RUN_ENDED, SalsaAgentElement, watch } from './agent.ts';",
                                 "export { type Run, RUN_ENDED, SalsaAgentElement } from './agent.ts';"))
        self.assertEqual(texts(got, "breaking"), ["@salsa/elements: watch was removed (not deprecated)"])
        self.assertEqual(texts(got, "addition"), [])
        # A class that goes is said once, not once a member.
        got = found(BASE, edited("index.d.ts", "export * from './lists.ts';\n", "export { type Source } from './lists.ts';\n"))
        self.assertEqual(texts(got, "breaking"), ["@salsa/elements: SalsaTargetsElement was removed (not deprecated)"])

    def test_a_removed_or_changed_member_is_breaking_and_a_tag_too(self) -> None:
        got = found(BASE, edited("agent.d.ts", "    close(): void;\n", ""))
        self.assertIn("@salsa/elements: SalsaAgentElement.close was removed (not deprecated)", texts(got, "breaking"))
        got = found(BASE, edited("agent.d.ts", "    set target(value: string);\n", ""))
        self.assertTrue(any(t.startswith("@salsa/elements: SalsaAgentElement.target changed (not deprecated)") for t in texts(got, "breaking")), got)
        got = found(BASE, edited("model.d.ts", "'running' | 'done'", "string"))
        self.assertEqual(len(texts(got, "breaking")), 1)
        self.assertIn("was  readonly state: 'running' | 'done'", texts(got, "breaking")[0])
        self.assertIn("is   readonly state: string", texts(got, "breaking")[0])
        got = found(BASE, edited("index.d.ts", "export declare function mint(target: string): Promise<Ticket>;", "export declare function mint(target: string, user: string): Promise<Ticket>;"))
        self.assertTrue(texts(got, "breaking")[0].startswith("@salsa/elements: mint changed"))
        got = found(BASE, edited("index.d.ts", "        'salsa-agent': SalsaAgentElement;\n", ""))
        self.assertEqual(texts(got, "breaking"), ["@salsa/elements, the page's HTMLElementTagNameMap: salsa-agent was removed (not deprecated)"])
        # What an export names, though no entry exports it.
        got = found(BASE, edited("agent.d.ts", "readonly provider?: string;", "readonly provider: string;"))
        self.assertTrue(texts(got, "breaking")[0].startswith("@salsa/elements, named by its exports: Options.provider changed"))

    def test_what_is_added_is_an_addition_but_a_required_member_of_an_interface_a_host_may_make(self) -> None:
        got = found(BASE, edited("agent.d.ts", "    get current(): Run | null;", "    get current(): Run | null;\n    stop(): void;"))
        self.assertEqual((texts(got, "breaking"), texts(got, "addition")), ([], ["@salsa/elements: SalsaAgentElement.stop was added"]))
        got = found(BASE, edited("model.d.ts", "    readonly note?: string;", "    readonly note?: string;\n    readonly tokens?: number;"))
        self.assertEqual((texts(got, "breaking"), texts(got, "addition")), ([], ["@salsa/elements: Run.tokens was added"]))
        got = found(BASE, edited("model.d.ts", "    readonly note?: string;", "    readonly note?: string;\n    readonly tokens: number;"))
        self.assertEqual(len(texts(got, "breaking")), 1)
        self.assertIn("Run.tokens was added, a required member of an interface a host may make", texts(got, "breaking")[0])
        self.assertIsNone(got[0].deprecated, "nothing released is removed: no deprecation could come first")
        # An event map and the tag map are Salsa's to make: a new event or tag is an addition.
        got = found(BASE, edited("index.d.ts", "    'salsa-run': CustomEvent<Run>;", "    'salsa-run': CustomEvent<Run>;\n    'salsa-end': CustomEvent<null>;"))
        self.assertEqual((texts(got, "breaking"), texts(got, "addition")), ([], ["@salsa/elements: SalsaAgentElementEventMap.salsa-end was added"]))
        got = found(BASE, edited("index.d.ts", "        'salsa-agent': SalsaAgentElement;", "        'salsa-agent': SalsaAgentElement;\n        'salsa-more': SalsaAgentElement;"))
        self.assertEqual((texts(got, "breaking"), texts(got, "addition")), ([], ["@salsa/elements, the page's HTMLElementTagNameMap: salsa-more was added"]))
        got = found(BASE, edited("index.d.ts", "export declare function mint", "export declare const MORE: number;\nexport declare function mint"))
        self.assertEqual(texts(got, "addition"), ["@salsa/elements: MORE was added"])

    def test_what_was_deprecated_in_the_release_is_said_so_when_it_goes(self) -> None:
        old = edited("agent.d.ts", "    close(): void;", "    /** @deprecated Use `stop()`. */\n    close(): void;")
        old = edited("agent.d.ts", "export declare function watch", "/**\n * What to watch.\n * @deprecated Use `current`.\n */\nexport declare function watch", old)
        self.assertEqual(found(BASE, old), [], "a deprecation changes nothing a host uses")
        new = edited("agent.d.ts", "    close(): void;\n", "")
        new = edited("index.d.ts", "SalsaAgentElement, watch }", "SalsaAgentElement }", new)
        got = found(old, new)
        self.assertEqual(sorted((f.text, f.deprecated) for f in got if "Base" not in f.text), [
            ("@salsa/elements: SalsaAgentElement.close was removed (deprecated)", True),
            ("@salsa/elements: watch was removed (deprecated)", True),
        ])

    def test_an_export_that_becomes_a_type_only_is_breaking(self) -> None:
        # A host's `instanceof SalsaAgentElement` and its call of watch() no longer compile.
        listed = "export { type Run, RUN_ENDED, SalsaAgentElement, watch } from './agent.ts';"
        got = found(BASE, edited("index.d.ts", listed, listed.replace(" SalsaAgentElement,", " type SalsaAgentElement,")))
        self.assertEqual(len(got), 1, got)
        self.assertTrue(got[0].text.startswith("@salsa/elements: SalsaAgentElement changed (not deprecated)"), got)
        self.assertIn("is   as a type only: class SalsaAgentElement extends Base", got[0].text)
        got = found(BASE, edited("index.d.ts", listed, listed.replace("export { type Run,", "export type { Run,")))
        self.assertEqual([t.split(" changed")[0] for t in texts(got, "breaking")],
                         ["@salsa/elements: RUN_ENDED", "@salsa/elements: SalsaAgentElement", "@salsa/elements: watch"])
        got = found(BASE, edited("index.d.ts", "export * from './lists.ts';", "export type * from './lists.ts';"))
        self.assertEqual([t.split(" changed")[0] for t in texts(got, "breaking")], ["@salsa/elements: SalsaTargetsElement"])
        got = found(BASE, edited("agent.d.ts", "export { type Run, RUN_ENDED } from './model.ts';", "export type { Run, RUN_ENDED } from './model.ts';"))
        self.assertEqual([t.split(" changed")[0] for t in texts(got, "breaking")], ["@salsa/elements: RUN_ENDED"], "at any step of the way to it")
        # An interface is a type however it is exported; and so is what an export merely names.
        self.assertEqual(found(BASE, edited("index.d.ts", listed, listed.replace("{ type Run,", "{ Run,"))), [])
        old = edited("model.d.ts", "/** A run. */", "export declare class Clock {\n    now(): number;\n}\n/** A run. */")
        old = edited("agent.d.ts", "import { type Run } from './model.ts';", "import { Clock, type Run } from './model.ts';", old)
        old = edited("agent.d.ts", "    get current(): Run | null;", "    get current(): Run | null;\n    readonly clock: Clock;", old)
        self.assertIn("@salsa/elements, named by its exports: Clock.now", stability.surface(stability.Report(report(old), "r"), ENTRY))
        self.assertEqual(found(old, edited("agent.d.ts", "import { Clock, type Run }", "import { type Clock, type Run }", old)), [])

    def test_a_statement_it_cant_read_is_a_problem_not_a_pass(self) -> None:
        with self.assertRaises(stability.Problem):
            stability.Report(report({"index.d.ts": "export = something;\n"}), "r")
        with self.assertRaises(stability.Problem):
            stability.surface(stability.Report(report({"index.d.ts": "export { gone } from './agent.ts';\n", "agent.d.ts": "export {};\n"}), "r"), ENTRY)


def contract(**changes) -> dict:
    doc = {
        "openapi": "3.1.0",
        "info": {"title": "t", "version": "1.4.0"},
        "security": [{"dpop": []}],
        "paths": {
            "/runs": {
                "post": {
                    "operationId": "run_create", "summary": "Start a run", "security": [{"dpop": []}, {"session": []}],
                    "requestBody": {"required": True, "content": {"application/json": {"schema": {"$ref": "#/components/schemas/RunRequest"}}}},
                    "responses": {"201": {"description": "It started.", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Run"}}}},
                                  "400": {"$ref": "#/components/responses/Problem"}},
                },
                "get": {
                    "operationId": "run_list",
                    "parameters": [{"name": "limit", "in": "query", "schema": {"type": "integer", "minimum": 1, "maximum": 100}}],
                    "responses": {"200": {"description": "A page.", "content": {"application/json": {"schema": {"type": "object", "required": ["items"], "properties": {"items": {"type": "array", "items": {"$ref": "#/components/schemas/Run"}}}}}}}},
                },
            },
            "/runs/{id}": {
                "parameters": [{"name": "id", "in": "path", "required": True, "schema": {"type": "string"}}],
                "delete": {"operationId": "run_stop", "responses": {"204": {"description": "Stopped."}}},
            },
        },
        "components": {
            "responses": {"Problem": {"description": "No.", "content": {"application/problem+json": {"schema": {"type": "object"}}}}},
            "schemas": {
                "RunRequest": {"type": "object", "required": ["task"], "additionalProperties": False, "properties": {
                    "task": {"type": "string", "maxLength": 4000, "description": "What to do."},
                    "mode": {"enum": ["act", "plan"]},
                    "on": {"oneOf": [{"type": "object", "properties": {"kind": {"const": "target"}, "name": {"type": "string"}}},
                                     {"type": "object", "properties": {"kind": {"const": "skill"}}}]},
                }},
                "Run": {"type": "object", "required": ["id", "state"], "properties": {
                    "id": {"type": "string"}, "state": {"enum": ["running", "done"]}, "note": {"type": ["string", "null"]},
                }},
            },
        },
    }
    for pointer, value in changes.items():
        node = doc
        parts = pointer.split("|")
        for part in parts[:-1]:
            node = node[part]
        if value is None:
            del node[parts[-1]]
        else:
            node[parts[-1]] = value
    return doc


RUN = "components|schemas|Run|"
REQ = "components|schemas|RunRequest|"


class Api(unittest.TestCase):
    def got(self, **changes) -> tuple[list[str], list[str]]:
        f = stability.compare_contracts(contract(), contract(**changes))
        return texts(f, "breaking"), texts(f, "addition")

    def test_nothing_differs_for_words(self) -> None:
        self.assertEqual(self.got(), ([], []))
        self.assertEqual(self.got(**{REQ + "properties|task|description": "The task, in words.", "paths|/runs|post|summary": "Starts one"}), ([], []))

    def test_a_removed_operation_is_breaking_and_a_new_one_an_addition(self) -> None:
        self.assertEqual(self.got(**{"paths|/runs/{id}|delete": None}), (["the operation run_stop (DELETE /runs/{id}) was removed (not deprecated)"], []))
        self.assertEqual(self.got(**{"paths|/runs/{id}": None})[0], ["the operation run_stop (DELETE /runs/{id}) was removed (not deprecated)"])
        new = {"operationId": "run_get", "responses": {"200": {"description": "It."}}}
        self.assertEqual(self.got(**{"paths|/runs/{id}|get": new}), ([], ["the operation run_get (GET /runs/{id}) was added"]))
        breaking, _ = self.got(**{"paths|/runs/{id}|delete|operationId": "run_end"})
        self.assertIn("is now called run_end", breaking[0])

    def test_what_a_request_must_carry(self) -> None:
        self.assertEqual(self.got(**{REQ + "required": ["task", "mode"]})[0], ["RunRequest, in a request: mode is now required (not deprecated)".replace(" (not deprecated)", "")])
        breaking, additions = self.got(**{REQ + "properties|budget": {"type": "integer"}})
        self.assertEqual((breaking, additions), ([], ["RunRequest, in a request: budget was added"]))
        breaking, _ = self.got(**{REQ + "properties|budget": {"type": "integer"}, REQ + "required": ["task", "budget"]})
        self.assertEqual(breaking, ["RunRequest, in a request: budget, a new member, is required"])
        self.assertEqual(self.got(**{REQ + "properties|mode": None})[0], ["RunRequest, in a request: mode was removed (not deprecated)"])
        self.assertEqual(self.got(**{REQ + "properties|mode|enum": ["act"]})[0], ['RunRequest, in a request.mode no longer takes "plan" (not deprecated)'])
        self.assertEqual(self.got(**{REQ + "properties|mode|enum": ["act", "plan", "ask"]}), ([], ['RunRequest, in a request.mode takes "ask" too']))
        self.assertEqual(self.got(**{REQ + "properties|task|maxLength": 2000})[0], ["RunRequest, in a request.task: maxLength is 2000, and was 4000"])
        self.assertEqual(self.got(**{REQ + "properties|task|maxLength": 8000}), ([], ["RunRequest, in a request.task: maxLength is 8000, and was 4000"]))
        self.assertEqual(self.got(**{REQ + "properties|task|type": "integer"})[0], ["RunRequest, in a request.task no longer takes string (not deprecated)"])
        arms = contract()["components"]["schemas"]["RunRequest"]["properties"]["on"]["oneOf"]
        self.assertEqual(self.got(**{REQ + "properties|on|oneOf": arms[:1]})[0], ['RunRequest, in a request.on: the alternative kind "skill" is no longer taken (not deprecated)'])
        more = [*arms, {"type": "object", "properties": {"kind": {"const": "group"}}}]
        self.assertEqual(self.got(**{REQ + "properties|on|oneOf": more}), ([], ['RunRequest, in a request.on: the alternative kind "group" was added']))

    def test_parameters_and_the_ways_to_authenticate(self) -> None:
        self.assertEqual(self.got(**{"paths|/runs|get|parameters": []})[0], ["run_list: the query parameter limit was removed (not deprecated)"])
        both = [{"name": "limit", "in": "query", "schema": {"type": "integer", "minimum": 1, "maximum": 100}}, {"name": "q", "in": "query", "schema": {"type": "string"}}]
        self.assertEqual(self.got(**{"paths|/runs|get|parameters": both}), ([], ["run_list: the query parameter q was added"]))
        both[1]["required"] = True
        self.assertEqual(self.got(**{"paths|/runs|get|parameters": both})[0], ["run_list: q, a new query parameter, is required"])
        tighter = [{"name": "limit", "in": "query", "schema": {"type": "integer", "minimum": 1, "maximum": 50}}]
        self.assertEqual(self.got(**{"paths|/runs|get|parameters": tighter})[0], ["run_list: the query parameter limit: maximum is 50, and was 100"])
        self.assertEqual(self.got(**{"paths|/runs|post|security": [{"session": []}]})[0], ["run_create no longer takes dpop (not deprecated)"])
        # run_list takes the document's default (dpop), and now a session too.
        self.assertEqual(self.got(**{"paths|/runs|get|security": [{"dpop": []}, {"session": []}]}), ([], ["run_list takes session too"]))
        # Two schemes together where either did: a call with one no longer passes.
        self.assertEqual(self.got(**{"paths|/runs|post|security": [{"dpop": [], "session": []}]}),
                         (["run_create no longer takes dpop (not deprecated)", "run_create no longer takes session (not deprecated)"], []))
        self.assertEqual(self.got(**{"paths|/runs|get|security": [{"dpop": []}, {"dpop": [], "session": []}]}), ([], []), "no new way: dpop alone passed")
        # An operation anyone could call, and one that no longer asks who calls.
        public = {"paths|/runs|get|security": []}
        self.assertEqual(self.got(**public), ([], ["run_list takes a call with no credentials too"]))
        closed = stability.compare_contracts(contract(**public), contract())
        self.assertEqual((texts(closed, "breaking"), texts(closed, "addition")), (["run_list no longer takes a call with no credentials (not deprecated)"], []))

    def test_what_an_answer_gives(self) -> None:
        self.assertEqual(self.got(**{RUN + "properties|note": None})[0], ["Run, in an answer: note was removed (not deprecated)"])
        self.assertEqual(self.got(**{RUN + "required": ["id"]})[0], ["Run, in an answer: state may now be absent (not deprecated)"])
        self.assertEqual(self.got(**{RUN + "properties|id|type": ["string", "null"]})[0], ["Run, in an answer.id may now be null (not deprecated)"])
        self.assertEqual(self.got(**{RUN + "properties|note|type": "string"}), ([], []), "narrower: a client reads it as before")
        # A client ignores a member and a value it doesn't know.
        self.assertEqual(self.got(**{RUN + "properties|tokens": {"type": "integer"}, RUN + "required": ["id", "state", "tokens"]}), ([], ["Run, in an answer: tokens was added"]))
        self.assertEqual(self.got(**{RUN + "properties|state|enum": ["running", "done", "failed"]}), ([], ['Run, in an answer.state may be "failed" too']))
        self.assertEqual(self.got(**{"paths|/runs|post|responses|201": None})[0], ["run_create no longer answers 201 (not deprecated)"])
        self.assertEqual(self.got(**{"paths|/runs|post|responses|409": {"$ref": "#/components/responses/Problem"}}), ([], ["run_create may answer 409"]))
        # Run is in a request nowhere: its required list tightening isn't a request's.
        self.assertEqual(self.got(**{RUN + "required": ["id", "state", "note"]}), ([], []))

    def test_a_schema_that_names_itself_is_compared_once_under_another_name_too(self) -> None:
        old = contract(**{RUN + "properties|children": {"type": "array", "items": {"$ref": "#/components/schemas/Run"}}})
        self.assertEqual(stability.compare_contracts(contract(), old), [stability.Finding("addition", "Run, in an answer: children was added")])
        self.assertEqual(stability.compare_contracts(old, old), [])
        new = json.loads(json.dumps(old).replace('#/components/schemas/Run"', '#/components/schemas/Step"'))
        new["components"]["schemas"]["Step"] = new["components"]["schemas"].pop("Run")
        self.assertEqual(stability.compare_contracts(old, new), [], "a schema's name isn't in what is sent")
        del new["components"]["schemas"]["Step"]["properties"]["note"]
        self.assertEqual([f.text for f in stability.compare_contracts(old, new)], ["Run (now Step), in an answer: note was removed (not deprecated)"])

    def test_what_was_deprecated_in_the_release(self) -> None:
        old = contract(**{"paths|/runs/{id}|delete|deprecated": True, RUN + "properties|note|deprecated": True})
        self.assertEqual(stability.compare_contracts(contract(), old), [], "a deprecation changes nothing a client uses")
        new = copy.deepcopy(old)
        del new["paths"]["/runs/{id}"]["delete"]
        del new["components"]["schemas"]["Run"]["properties"]["note"]
        got = stability.compare_contracts(old, new)
        self.assertEqual(sorted((f.text, f.deprecated) for f in got), [
            ("Run, in an answer: note was removed (deprecated)", True),
            ("the operation run_stop (DELETE /runs/{id}) was removed (deprecated)", True),
        ])


B = stability.Finding("breaking", "x was removed (not deprecated)", False)
BD = stability.Finding("breaking", "x was removed (deprecated)", True)
A = stability.Finding("addition", "y was added")


class Versions(unittest.TestCase):
    def holds(self, released: str, current: str, found: list[stability.Finding]) -> bool:
        return stability.verdict("s", stability.version(released, "r"), stability.version(current, "c"), found) == []

    def test_a_version_never_goes_back_and_nothing_changed_needs_none(self) -> None:
        self.assertFalse(self.holds("1.4.0", "1.3.9", []))
        self.assertTrue(self.holds("1.4.0", "1.4.0", []))
        self.assertTrue(self.holds("0.1.0", "0.1.0", []))
        with self.assertRaises(stability.Problem):
            stability.version("1.4", "c")

    def test_from_1_0_0_a_breaking_change_needs_a_new_major_version(self) -> None:
        for current in ("1.4.0", "1.4.1", "1.5.0", "1.99.0"):
            self.assertFalse(self.holds("1.4.0", current, [BD]), current)
            why = stability.verdict("s", (1, 4, 0), stability.version(current, "c"), [BD])
            self.assertIn("a breaking change needs a new major version, 2.0.0", why[0])
        self.assertTrue(self.holds("1.4.0", "2.0.0", [BD, A]))
        # And only for what the release had deprecated.
        self.assertFalse(self.holds("1.4.0", "2.0.0", [B]))
        self.assertIn("without 1.4.0 having deprecated it", stability.verdict("s", (1, 4, 0), (2, 0, 0), [B])[0])
        self.assertTrue(self.holds("1.4.0", "2.0.0", [stability.Finding("breaking", "a new member is required", None)]))

    def test_from_1_0_0_an_addition_needs_a_new_minor_version(self) -> None:
        self.assertFalse(self.holds("1.4.0", "1.4.0", [A]))
        self.assertFalse(self.holds("1.4.0", "1.4.7", [A]))
        self.assertIn("a new minor version, 1.5.0", stability.verdict("s", (1, 4, 0), (1, 4, 7), [A])[0])
        self.assertTrue(self.holds("1.4.0", "1.5.0", [A]))
        self.assertTrue(self.holds("1.4.0", "2.0.0", [A]))

    def test_before_1_0_0_a_breaking_change_needs_a_new_minor_version_and_an_addition_any_new_one(self) -> None:
        self.assertFalse(self.holds("0.1.0", "0.1.0", [B]))
        self.assertFalse(self.holds("0.1.0", "0.1.9", [B]))
        self.assertIn("needs a new minor version, 0.2.0", stability.verdict("s", (0, 1, 0), (0, 1, 9), [B])[0])
        self.assertTrue(self.holds("0.1.0", "0.2.0", [B]), "nothing has to be deprecated first before 1.0.0")
        self.assertTrue(self.holds("0.1.0", "1.0.0", [B, A]))
        self.assertFalse(self.holds("0.22.0", "0.22.0", [A]))
        self.assertTrue(self.holds("0.22.0", "0.22.1", [A]))
        self.assertTrue(self.holds("0.22.0", "0.23.0", [A]))


class Tree(unittest.TestCase):
    """The check itself, on a copy of this tree's own files."""

    def setUp(self) -> None:
        self.root = Path(tempfile.mkdtemp(prefix="salsa-stability-"))
        self.addCleanup(shutil.rmtree, self.root, ignore_errors=True)
        for rel in (*stability.REPORTS.values(), stability.CONTRACT, "web/packages/client/package.json", "web/packages/elements/package.json",
                    *stability.API_PACKAGE,
                    *(p.relative_to(REPO).as_posix() for p in (REPO / stability.RELEASED).glob("*"))):
            (self.root / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(REPO / rel, self.root / rel)
        # A release to hold the tree to: the tree itself, so that only what a test changes differs
        # (the check on the tree as it is, against the last release, is the gate's own line).
        self.run_check("record")

    def run_check(self, *args: str) -> subprocess.CompletedProcess:
        return subprocess.run([sys.executable, "-I", str(HERE / "stability.py"), *args, "--root", str(self.root)], capture_output=True, text=True)

    def edit(self, rel: str, change) -> None:
        path = self.root / rel
        text = path.read_text(encoding="utf-8")
        new = change(text)
        self.assertNotEqual(text, new, f"{rel}: the test's edit changed nothing")
        path.write_text(new, encoding="utf-8")

    def versions(self, packages: str | None = None, api: str | None = None) -> None:
        if packages is not None:
            for name in stability.PACKAGES:
                self.edit(f"web/packages/{name}/package.json", lambda t: re.sub(r'("version": ")[^"]+', rf"\g<1>{packages}", t, count=1))
                self.edit(stability.REPORTS[name], lambda t: re.sub(r"^(// The public API of \S+ )\S+:", rf"\g<1>{packages}:", t, count=1))
        if api is not None:
            self.edit(stability.CONTRACT, lambda t: re.sub(r'("version": ")[^"]+', rf"\g<1>{api}", t, count=1))
            # @salsa/api follows, as `just sdk-gen` has it (test_salsa_api_has_the_apis_version).
            self.assertEqual(self.run_check("api-version").returncode, 0)

    def released(self) -> stability.State:
        return stability.released(self.root)

    def test_it_holds_on_the_tree_as_it_was_released(self) -> None:
        run = self.run_check()
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertIn("nothing differs for a host", run.stdout)

    def test_a_removed_export_fails_until_the_version_says_it_breaks(self) -> None:
        # TicketError, which every host's ticket source throws, leaves @salsa/client's entry.
        self.edit(stability.REPORTS["client"], lambda t: re.sub(r"(export \{[^}]*?)\bTicketError, ", r"\1", t, count=1))
        run = self.run_check()
        self.assertEqual(run.returncode, 1, run.stdout)
        self.assertIn("breaking: @salsa/client: TicketError was removed", run.stdout)
        was = self.released().packages
        if was[0] == 0:
            self.assertIn(f"a breaking change before 1.0.0 needs a new minor version, 0.{was[1] + 1}.0", run.stderr)
            self.versions(packages=f"0.{was[1]}.{was[2] + 1}")
            self.assertEqual(self.run_check().returncode, 1, "a patch version doesn't say it breaks")
            self.versions(packages=f"0.{was[1] + 1}.0")
            run = self.run_check()
            self.assertEqual(run.returncode, 0, run.stderr)
            self.assertIn("breaking: @salsa/client: TicketError was removed", run.stdout)
        else:
            self.assertIn(f"a breaking change needs a new major version, {was[0] + 1}.0.0", run.stderr)
            self.versions(packages=f"{was[0]}.{was[1] + 1}.0")
            self.assertEqual(self.run_check().returncode, 1, "a minor version doesn't say it breaks")

    def test_a_removed_operation_fails_until_the_version_says_it_breaks(self) -> None:
        def without_embed_ticket(text: str) -> str:
            doc = json.loads(text)
            self.assertEqual(doc["paths"]["/embed/tickets"]["post"]["operationId"], "embed_ticket")
            del doc["paths"]["/embed/tickets"]
            return json.dumps(doc, indent=2)

        self.edit(stability.CONTRACT, without_embed_ticket)
        run = self.run_check()
        self.assertEqual(run.returncode, 1, run.stdout)
        self.assertIn("breaking: the operation embed_ticket (POST /embed/tickets) was removed", run.stdout)
        was = self.released().api
        if was[0] == 0:
            self.assertIn(f"a breaking change before 1.0.0 needs a new minor version, 0.{was[1] + 1}.0", run.stderr)
            self.versions(api=f"0.{was[1]}.{was[2] + 1}")
            self.assertEqual(self.run_check().returncode, 1, "a patch version doesn't say it breaks")
            self.versions(api=f"0.{was[1] + 1}.0")
            self.assertEqual(self.run_check().returncode, 0)
        else:
            self.assertIn(f"a breaking change needs a new major version, {was[0] + 1}.0.0", run.stderr)

    def test_from_1_0_0_both_fail_without_a_new_major_version(self) -> None:
        # The same tree, released as 1.4.0 (packages) and 1.2.0 (the API).
        self.versions(packages="1.4.0", api="1.2.0")
        self.assertIn("recorded", self.run_check("record").stdout)
        self.assertEqual(self.run_check().returncode, 0)
        self.edit(stability.REPORTS["client"], lambda t: re.sub(r"(export \{[^}]*?)\bTicketError, ", r"\1", t, count=1))
        self.edit(stability.CONTRACT, lambda t: json.dumps({**json.loads(t), "paths": {k: v for k, v in json.loads(t)["paths"].items() if k != "/embed/tickets"}}, indent=2))
        for packages, api in (("1.4.0", "1.2.0"), ("1.4.1", "1.2.1"), ("1.5.0", "1.3.0")):
            if (packages, api) != ("1.4.0", "1.2.0"):
                self.versions(packages=packages, api=api)
            run = self.run_check()
            self.assertEqual(run.returncode, 1, f"{packages} {api}: {run.stdout}")
            self.assertIn("@salsa/client and @salsa/elements " + packages + " breaks hosts written for 1.4.0", run.stderr)
            self.assertIn("a breaking change needs a new major version, 2.0.0", run.stderr)
            self.assertIn("the API " + api + " breaks hosts written for 1.2.0", run.stderr)
        # A new major version says it breaks; and then the rule asks that 1.x deprecated them first.
        self.versions(packages="2.0.0", api="2.0.0")
        run = self.run_check()
        self.assertEqual(run.returncode, 1)
        self.assertNotIn("needs a new major version", run.stderr)
        self.assertIn("without 1.4.0 having deprecated it", run.stderr)
        self.assertIn("without 1.2.0 having deprecated it", run.stderr)
        # A tree that breaks the rule isn't recorded as a release.
        refused = self.run_check("record")
        self.assertEqual(refused.returncode, 1)
        self.assertIn("isn't recorded", refused.stderr)

    def test_salsa_api_has_the_apis_version(self) -> None:
        # The API's version moves and @salsa/api's doesn't: the check fails, naming each place.
        was = self.released().api
        bumped = f"{was[0]}.{was[1]}.{was[2] + 1}"
        self.edit(stability.CONTRACT, lambda t: re.sub(r'("version": ")[^"]+', rf"\g<1>{bumped}", t, count=1))
        run = self.run_check()
        self.assertEqual(run.returncode, 1, run.stdout)
        self.assertIn(f"web/packages/api/package.json has @salsa/api {stability.dotted(was)}, and the API is {bumped}", run.stderr)
        self.assertIn("just sdk-gen", run.stderr)
        # api-version writes it in each place (@salsa/sdk's dependency among them), and nothing else of
        # those files.
        before = {rel: (self.root / rel).read_text(encoding="utf-8") for rel in stability.API_PACKAGE}
        wrote = self.run_check("api-version")
        self.assertEqual(wrote.returncode, 0, wrote.stderr)
        for rel in stability.API_PACKAGE:
            self.assertIn(f"@salsa/api is {bumped} in {rel}", wrote.stdout)
            after = (self.root / rel).read_text(encoding="utf-8")
            self.assertEqual(after.replace(f'"{bumped}"', f'"{stability.dotted(was)}"'), before[rel], rel)
            self.assertEqual(after.count(f'"{bumped}"'), len(stability.API_PACKAGE[rel]), rel)
        places = sum(len(patterns) for patterns in stability.API_PACKAGE.values())
        self.assertEqual(places, 6)
        self.assertEqual([v for _, v in stability.api_package_versions(self.root)], [bumped] * places)
        run = self.run_check()
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertIn("@salsa/api has the API's version already", self.run_check("api-version").stdout)
        # A file where the version can't be found once is said, not guessed at.
        self.edit("web/package.json", lambda t: t.replace('"@salsa/api": ', '"@salsa/api-client": '))
        run = self.run_check()
        self.assertEqual(run.returncode, 1)
        self.assertIn("web/package.json: @salsa/api's version is found 0 times", run.stderr)

    def test_an_addition_needs_a_new_version_and_a_release_nobody_edits(self) -> None:
        self.edit(stability.CONTRACT, lambda t: json.dumps({**json.loads(t), "paths": {**json.loads(t)["paths"], "/more": {"get": {"operationId": "more", "responses": {"204": {"description": "More."}}}}}}, indent=2))
        run = self.run_check()
        self.assertEqual(run.returncode, 1, run.stdout)
        self.assertIn("added: the operation more (GET /more) was added", run.stdout)
        self.assertIn("what is added needs a new version", run.stderr)
        was = self.released().api
        self.versions(api=f"{was[0]}.{was[1] + 1}.0")
        self.assertEqual(self.run_check().returncode, 0)
        # The release's files are what `record` wrote: one edited by hand is refused.
        import gzip
        path = self.root / stability.RELEASED / "openapi.json.gz"
        path.write_bytes(gzip.compress(gzip.decompress(path.read_bytes()).replace(b'"embed_ticket"', b'"embed_tickets"'), mtime=0))
        run = self.run_check()
        self.assertEqual(run.returncode, 1)
        self.assertIn("nobody edits a release", run.stderr)


if __name__ == "__main__":
    unittest.main()
