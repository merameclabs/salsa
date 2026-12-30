#!/usr/bin/env python3
"""The fake provider's transcripts (checks/app/vendor.py), made from short steps: the one place that
knows what a model's answer holds. The checks (checks/app/runs.sh, checks/embed), the e2e helpers
(web/tests/e2e/app-runs-helpers.ts), the harness (tools/harness/transcript, agent-run) and the lab's
browser walk all make theirs here, so a new tool of the runner's, or a change to how a run ends, is
one edit to this file. Run with `python3 -I`; the standard library only.

    transcript.py [--out FILE] [--vendor openai|gemini] STEP...

prints (or writes to FILE) {"vendor", "source", "steps", "exchanges"}: vendor.py's format.

With `--vendor openai` the same steps are OpenAI's Responses API answers, as the runner's wire
(crates/salsa-edge/src/runner/openai.rs) reads them: exchange N's id `resp_N`;
words a `message`; each call of the runner's own tools a `function_call` (`call_N_K`, its
arguments as JSON text); the toolset's calls of a turn one `computer_call` (`call_N_K`, K of its
first) whose `actions` are OpenAI's: `click X Y` a left click, `type`, `key KEYS` a `keypress`
(`Return` as ENTER, other names in capitals), `screenshot`, and `computer NAME JSON` OpenAI's
action NAME with JSON's fields. A turn's status is `completed`; `stop max_tokens` makes it
`incomplete` (max_output_tokens), and `stop R` any other reason R. There (and with `--vendor gemini`,
below), and only there,

    safety CODE MESSAGE  a pending safety check on the last answer's computer call (its first, if
                         words split it in two): the runner holds its act for the person, and
                         acknowledges the check once it ran

With `--vendor gemini` they are Gemini's Interactions API answers, as the runner's wire
(crates/salsa-edge/src/runner/gemini.rs) reads them: exchange N's id `int_N`;
words a `model_output` step; each call a `function_call` step (`fc_N_K`, its arguments as they
are), the toolset's as the desktop environment's functions: `click X Y` a `click` at (X, Y) of its
0–999 grid (500 500 is the screen's middle), `type`, `key KEYS` a `press_key` (`Return` as enter),
`screenshot` a `take_screenshot`, and `computer NAME JSON` the function NAME with JSON's arguments;
`type TEXT with press_enter true` (or `with clear_before_typing true`) carries that argument too.
With either vendor a short step (`click`, `type`, `key`, `screenshot`) with a field its mapping
can't carry is refused, not dropped: `computer NAME JSON` writes the action or function as it is.
A turn with calls is `requires_action`, one without `completed`; `stop max_tokens` makes it
`incomplete`, and `stop R` the status R. There, `safety DECISION EXPLANATION` sets the
`safety_decision` of the last answer's first computer call: `require_confirmation` holds its act
for the person, and its result acknowledges it once it ran; any other but `allowed` isn't run.

Each answer is a Messages API answer (the API's tool use, as gate 48's transcripts are), exchange
N (from 0, as vendor.py's log and --hold count them) with the id `msg_N`, its calls `toolu_N_K`
(K from 0), and the usage 1500 in, 60 out. The steps:

    say TEXT            words of the model's: they open a turn, and the calls after them are its
    shell CMD           the runner's terminal tools: shell (command),
    read PATH           read_file (path),
    write PATH TEXT     write_file (path, content)
    click X Y           the computer toolset's (a desktop's): left_click at (X, Y),
    type TEXT           type, key (`Return`, `ctrl+a`), screenshot,
    key KEYS
    screenshot
    computer NAME JSON  any other member of the toolset (double_click, scroll…), JSON its input
    ask_person KIND REASON   the runner's request for a person (login, 2fa, captcha, approval, other)
    show MARKS          the runner's marks on the person's view: MARKS the
                        JSON list of annotate's marks, in the image's pixels (Gemini's 0–999 grid
                        with --vendor gemini), `with clear true` removing the earlier ones first:
                        `show '[{"type": "circle", "rect": {"x": 600, "y": 300, "width": 200,
                        "height": 40}, "label": "Password"}]' + ask_person login 'Sign in'`
    wait_for WHAT       the runner's wait for a change, alone in its turn: its
                        check_every, until and (a terminal's) command set with `with`
    message_person TO TEXT   the runner's message to a person in their chat:
                        TO a Salsa user's email, or one `[teams] other_recipients` allows; its link set with `with link '"https://…"'`
    use_skill NAME JSON the runner's call that picks one of the person's skills:
                        NAME the skill's, JSON its inputs (`use_skill restart '{"service": "nginx"}'`)
    terminal JSON       the runner's program on a terminal, JSON its input:
                        `terminal '{"command": "./setup"}' terminal '{"keys": ["down", "enter"]}'`
    done                the runner's task_done, which ends the run: its summary is the turn's words
                        (`say Printed. done`), or "Done." when it has none
    tool NAME JSON      a call of any other tool, as it is
    +                   joins the next call to this one's turn: `click 10 10 + type hi + key Return`.
                        Without it, each call is a turn of its own (after the words before it).
    chat TEXT           a turn in words alone: the model asks the person, and the run waits for
                        their reply
    empty               a turn with no words and no call (the run ends, and says so)
    with FIELD JSON     sets FIELD of the last call's input: `ask_person 2fa Code with wait_seconds 10`
    on TARGET           the last call's target, in a run over several targets: `shell 'cat code' on
                        dev-ssh`, and the one a `wait_for` checks there
    use_desktop TARGET  the runner's call that moves the computer tool to another desktop
    stop REASON         the last turn's stop_reason (max_tokens: an answer cut off at its limit)
    usage IN OUT        the last turn's tokens
    cached N            of the last turn's IN tokens, those its provider read from its prompt cache,
                        after its `usage` if it has one: `usage 3000 60 cached 2900`. Each
                        vendor says it its own way, and the turn's tokens stay IN and OUT:
                        Anthropic's `cache_read_input_tokens` beside an `input_tokens` of
                        the rest, OpenAI's `input_tokens_details.cached_tokens` and Gemini's
                        `total_cached_tokens` among their input tokens
    thinking            a thinking block at the head of the last turn, as a model that thinks
                        answers (its text empty, its signature `sig_N`), once a turn: the runner
                        sends it back until a batch of old screenshots leaves the request.
                        The Messages API's only
    answer STATUS JSON  an exchange that answers JSON as it is (an error, or not a Messages answer)
    raw STATUS TEXT     one that answers TEXT as text/html (a gateway's page)
    header NAME VALUE   a header of the last exchange's answer: `answer 429 '{…}' header retry-after 1`
                        (a rate limit, which the edge asks again)

A turn with calls stops `tool_use`; one in words alone, or empty, `end_turn`.

A call is made as its steps say, right or wrong: a check may want the runner's refusal. `faults`
lists the calls of a transcript that the runner answers with an error, which only the model hears
(a step of a run over several targets with no `on`, an `ask_person` kind there is none of, a
`wait_for` that isn't one): tools/harness/agent-run refuses to start a run on those.

    transcript.py say "I'll run it." shell 'printf "X-%s\\n" DONE' say Printed. done
    transcript.py click 683 384 + type salsa + key Return + screenshot say Done. done
    transcript.py chat 'Which file?' say 'I read it.' read notes.txt done
    transcript.py shell 'cat /tmp/code' on dev-ssh click 400 300 + type 42 say Typed. done
    transcript.py say 'I wait.' wait_for 'the file' with check_every 2 with command '"test -e f"' say Came. done
"""

import json
import sys

MODEL = "claude-opus-5-5"
OPENAI_MODEL = "gpt-6.2-sol"
GEMINI_MODEL = "gemini-3.8-flash"
USAGE = (1500, 60)
# The runner's tools beside the toolset (crates/salsa-edge/src/runner/anthropic.rs): its end, its
# request for a person, its wait, its message to a person, and a terminal's four.
DONE_TOOL = "task_done"
ASK_TOOL = "ask_person"
WAIT_TOOL = "wait_for"
MESSAGE_TOOL = "message_person"
SKILL_TOOL = "use_skill"
SHOW_TOOL = "show_on_screen"
SOURCE = ("checks/app/transcript.py, from the Messages API's tool use "
          "(https://platform.claude.com/docs/en/agents-and-tools/tool-use/overview)")
OPENAI_SOURCE = ("checks/app/transcript.py --vendor openai, from the Responses API's function calling and "
                 "computer tool (https://developers.openai.com/api/docs/guides/tools-computer-use)")
GEMINI_SOURCE = ("checks/app/transcript.py --vendor gemini, from the Interactions API's function calling and "
                 "computer use (https://ai.google.dev/gemini-api/docs/computer-use)")
VENDORS = ("anthropic", "openai", "gemini")
# The desktop environment's functions (crates/salsa-edge/src/runner/gemini.rs's FUNCTIONS): a call
# of one is the computer's.
GEMINI_FUNCTIONS = ("click", "double_click", "triple_click", "middle_click", "right_click", "mouse_down", "mouse_up",
                    "move", "type", "drag_and_drop", "wait", "press_key", "key_down", "key_up", "hotkey",
                    "take_screenshot", "scroll")
# What the runner takes of its own tools' inputs (ASK_KINDS, ASK_WAIT_S, CHECK_EVERY_S, MAX_WHAT and
# MAX_COMMAND there; MAX_REQUEST_REASON_BYTES in crates/salsa-proto/src/control.rs): `faults` reads
# them, and test_transcript.py holds them to the runner's.
USE_DESKTOP = "use_desktop"
TERMINAL_TOOLS = ("shell", "read_file", "write_file", "terminal")
ASK_KINDS = ("login", "2fa", "captcha", "approval", "other")
ASK_WAIT_S = (10, 3600)
MAX_REASON_BYTES = 500
CHECK_EVERY_S = (2, 86_400)
MAX_WHAT = 200
MAX_COMMAND = 4000
# message_person's text, in characters (MAX_MESSAGE in crates/salsa-edge/src/chat/mod.rs).
MAX_MESSAGE = 2000


class StepError(ValueError):
    pass


def build(steps: list[str], vendor: str = "anthropic") -> dict:
    """The transcript of `steps`: {"vendor", "source", "steps", "exchanges"}, as `vendor`'s API
    answers (`anthropic` or `openai`)."""
    if vendor not in VENDORS:
        raise StepError(f"no vendor {vendor!r}: {', '.join(VENDORS)}")
    exchanges: list[dict] = []
    state = {"open": False}  # whether the next call or words join the last turn

    def take(i: int, n: int, step: str) -> list[str]:
        args = steps[i + 1:i + 1 + n]
        if len(args) < n:
            raise StepError(f"`{step}` takes {n} argument(s): {' '.join(steps[i:])!r}")
        return args

    def last_turn(step: str) -> dict:
        if not exchanges or "response" not in exchanges[-1] or exchanges[-1].get("turn") is not True:
            raise StepError(f"`{step}` comes after a turn of the model's")
        return exchanges[-1]["response"]

    def new_turn() -> dict:
        n = len(exchanges)
        response = {
            "id": f"msg_{n}", "type": "message", "role": "assistant", "model": MODEL,
            "stop_reason": "end_turn", "stop_sequence": None,
            "usage": {"input_tokens": USAGE[0], "output_tokens": USAGE[1]}, "content": [],
        }
        exchanges.append({"status": 200, "response": response, "turn": True})
        return response

    def turn_for_words() -> dict:
        if state["open"]:
            return exchanges[-1]["response"]
        state["open"] = True
        return new_turn()

    def call(name: str, input_: dict, toolset: bool = False, short: bool = False) -> None:
        response = exchanges[-1]["response"] if state["open"] else new_turn()
        n = len(exchanges) - 1
        k = sum(1 for b in response["content"] if b["type"] == "tool_use")
        block: dict = {"type": "tool_use", "id": f"toolu_{n}_{k}", "name": name}
        if toolset:
            block["toolset_name"] = "computer"
        if short:
            block["short"] = True  # a short step's (`computer NAME JSON`'s is as it is): the vendors' mapping reads it
        block["input"] = input_
        response["content"].append(block)
        response["stop_reason"] = "tool_use"
        state["open"] = False

    def json_arg(text: str, step: str):
        try:
            return json.loads(text)
        except ValueError as e:
            raise StepError(f"`{step}`: {text!r} isn't JSON ({e})") from None

    def number(text: str, step: str) -> int:
        try:
            return int(text)
        except ValueError:
            raise StepError(f"`{step}`: {text!r} isn't a whole number") from None

    i = 0
    while i < len(steps):
        step = steps[i]
        if step == "say":
            (text,) = take(i, 1, step)
            turn_for_words()["content"].append({"type": "text", "text": text})
            i += 2
        elif step == "chat":
            (text,) = take(i, 1, step)
            state["open"] = False
            new_turn()["content"].append({"type": "text", "text": text})
            i += 2
        elif step == "empty":
            state["open"] = False
            new_turn()
            i += 1
        elif step == "+":
            if not exchanges or state["open"] or i + 1 == len(steps):
                raise StepError("`+` joins two calls: it comes between them")
            last_turn(step)
            state["open"] = True
            i += 1
        elif step == "shell":
            (command,) = take(i, 1, step)
            call("shell", {"command": command})
            i += 2
        elif step == "read":
            (path,) = take(i, 1, step)
            call("read_file", {"path": path})
            i += 2
        elif step == "write":
            path, content = take(i, 2, step)
            call("write_file", {"path": path, "content": content})
            i += 3
        elif step == "click":
            x, y = take(i, 2, step)
            call("left_click", {"coordinate": [number(x, step), number(y, step)]}, toolset=True, short=True)
            i += 3
        elif step in ("type", "key"):
            (text,) = take(i, 1, step)
            call(step, {"text": text}, toolset=True, short=True)
            i += 2
        elif step == "screenshot":
            call("screenshot", {}, toolset=True, short=True)
            i += 1
        elif step == "computer":
            name, input_ = take(i, 2, step)
            call(name, json_arg(input_, step), toolset=True)
            i += 3
        elif step == "ask_person":
            kind, reason = take(i, 2, step)
            call(ASK_TOOL, {"kind": kind, "reason": reason})
            i += 3
        elif step == "show":
            (marks,) = take(i, 1, step)
            marks = json_arg(marks, step)
            if not isinstance(marks, list):
                raise StepError(f"`show` takes a JSON list of marks: {steps[i + 1]!r}")
            call(SHOW_TOOL, {"marks": marks})
            i += 2
        elif step == "wait_for":
            (what,) = take(i, 1, step)
            call(WAIT_TOOL, {"what": what})
            i += 2
        elif step == "message_person":
            to, text = take(i, 2, step)
            call(MESSAGE_TOOL, {"to": to, "text": text})
            i += 3
        elif step == "use_skill":
            name, inputs = take(i, 2, step)
            call(SKILL_TOOL, {"name": name, "inputs": json_arg(inputs, step)})
            i += 3
        elif step == "terminal":
            (input_,) = take(i, 1, step)
            call("terminal", json_arg(input_, step))
            i += 2
        elif step == "done":
            response = exchanges[-1]["response"] if state["open"] else None
            words = [b["text"] for b in (response or {}).get("content", []) if b["type"] == "text"]
            call(DONE_TOOL, {"summary": words[0] if words else "Done."})
            i += 1
        elif step == "tool":
            name, input_ = take(i, 2, step)
            call(name, json_arg(input_, step))
            i += 3
        elif step == "with":
            field, value = take(i, 2, step)
            calls = [b for b in last_turn(step)["content"] if b["type"] == "tool_use"]
            if not calls:
                raise StepError("`with` comes after a call")
            calls[-1]["input"][field] = json_arg(value, step)
            i += 3
        elif step == "on":
            (target,) = take(i, 1, step)
            calls = [b for b in last_turn(step)["content"] if b["type"] == "tool_use"]
            if not calls:
                raise StepError("`on` comes after a call")
            calls[-1]["input"]["target"] = target
            i += 2
        elif step == "use_desktop":
            (target,) = take(i, 1, step)
            call(USE_DESKTOP, {"target": target})
            i += 2
        elif step == "safety":
            code, message = take(i, 2, step)
            if vendor not in ("openai", "gemini"):
                raise StepError("`safety` is OpenAI's or Gemini's: a pending safety check or a safety decision, in a "
                                "transcript made with --vendor openai or gemini")
            first = next((b for b in last_turn(step)["content"] if b["type"] == "tool_use" and b.get("toolset_name")), None)
            if first is None:
                raise StepError("`safety` comes after a computer call")
            first.setdefault("safety", []).append({"code": code, "message": message})
            i += 3
        elif step == "stop":
            (reason,) = take(i, 1, step)
            last_turn(step)["stop_reason"] = reason
            i += 2
        elif step == "usage":
            tokens_in, tokens_out = take(i, 2, step)
            if "cache_read_input_tokens" in last_turn(step)["usage"]:
                raise StepError("`usage` comes before the turn's `cached`")
            last_turn(step)["usage"] = {"input_tokens": number(tokens_in, step), "output_tokens": number(tokens_out, step)}
            i += 3
        elif step == "cached":
            (cached,) = take(i, 1, step)
            usage = last_turn(step)["usage"]
            if "cache_read_input_tokens" in usage:
                raise StepError("`cached` comes once a turn")
            if not 0 <= number(cached, step) <= usage["input_tokens"]:
                raise StepError(f"`cached {cached}` isn't some of the turn's {usage['input_tokens']} input tokens")
            # The Messages API's input_tokens are those it didn't read from the cache.
            last_turn(step)["usage"] = {"input_tokens": usage["input_tokens"] - number(cached, step),
                                        "cache_read_input_tokens": number(cached, step),
                                        "output_tokens": usage["output_tokens"]}
            i += 2
        elif step == "thinking":
            if vendor != "anthropic":
                raise StepError("`thinking` is the Messages API's: a thinking block, in a transcript made with no --vendor")
            content = last_turn(step)["content"]
            if any(b["type"] == "thinking" for b in content):
                raise StepError("`thinking` comes once a turn")
            content.insert(0, {"type": "thinking", "thinking": "", "signature": f"sig_{len(exchanges) - 1}"})
            i += 1
        elif step == "answer":
            status, body = take(i, 2, step)
            state["open"] = False
            exchanges.append({"status": number(status, step), "response": json_arg(body, step)})
            i += 3
        elif step == "header":
            name, value = take(i, 2, step)
            if not exchanges:
                raise StepError("`header` comes after an exchange")
            if not name or ":" in name:
                raise StepError(f"`header` takes a name and a value: {name!r} {value!r}")
            if any(c in name + value for c in "\r\n"):
                raise StepError(f"`header` takes one line: {name!r} {value!r}")
            exchanges[-1].setdefault("headers", {})[name] = value
            i += 3
        elif step == "raw":
            status, text = take(i, 2, step)
            state["open"] = False
            exchanges.append({"status": number(status, step), "raw": text, "content_type": "text/html"})
            i += 3
        else:
            raise StepError(f"no step {step!r} (transcript.py's docstring lists them)")
    if not exchanges:
        raise StepError("no steps: a transcript has at least one answer")
    for e in exchanges:
        if e.pop("turn", None) and vendor == "anthropic":
            for b in e["response"]["content"]:
                b.pop("short", None)  # the mapping's mark, read by the other vendors': no field of the API's
    if vendor == "openai":
        return {"vendor": "openai", "source": OPENAI_SOURCE, "steps": steps,
                "exchanges": [openai_exchange(n, e) for n, e in enumerate(exchanges)]}
    if vendor == "gemini":
        return {"vendor": "gemini", "source": GEMINI_SOURCE, "steps": steps,
                "exchanges": [gemini_exchange(n, e) for n, e in enumerate(exchanges)]}
    return {"vendor": "anthropic", "source": SOURCE, "steps": steps, "exchanges": exchanges}


def tokens_of(response: dict) -> tuple[int, int, int | None]:
    """A Messages answer's tokens as the other vendors count them: its whole input (what it read
    from the cache among it), its output, and what it read from the cache (None: it doesn't say)."""
    usage = response["usage"]
    cached = usage.get("cache_read_input_tokens")
    return usage["input_tokens"] + (cached or 0), usage["output_tokens"], cached


def openai_key(name: str) -> str:
    """A key's name as OpenAI's keypress gives it: `Return` as ENTER, a character as it is, other
    names in capitals."""
    if name.lower() in ("return", "enter"):
        return "ENTER"
    return name if len(name) == 1 else name.upper()


# The fields a short desktop step's call carries (`with FIELD JSON` adds one), and the more of them a
# vendor's mapping carries over: Gemini's `type` takes press_enter and clear_before_typing
# (crates/salsa-edge/src/runner/gemini.rs reads press_enter: Enter after the text). Any other is
# refused, not dropped: `computer NAME JSON` gives the vendor's action or function as it is.
STEP_FIELDS = {"left_click": ("click", ("coordinate",)), "type": ("type", ("text",)), "key": ("key", ("text",)),
               "screenshot": ("screenshot", ())}
CARRIED = {"openai": {}, "gemini": {"type": ("press_enter", "clear_before_typing")}}


def carried(vendor: str, block: dict) -> dict:
    """The fields of a short desktop step's call beyond its own that `vendor`'s mapping carries:
    one it can't is a StepError, never left out without a word."""
    step, own = STEP_FIELDS[block["name"]]
    more = CARRIED[vendor].get(block["name"], ())
    extra = {k: v for k, v in block["input"].items() if k not in own}
    wrong = sorted(k for k in extra if k not in more)
    if wrong:
        kind = "OpenAI's action" if vendor == "openai" else "Gemini's function"
        takes = f"takes {', '.join(more)} beside its own" if more else "takes no field beside its own"
        raise StepError(f"`{step}` with {', '.join(wrong)}: with --vendor {vendor} it {takes}, so {kind} would "
                        f"leave {'them' if len(wrong) > 1 else 'it'} out. Write `computer NAME JSON` for {kind} as it is")
    return extra


def openai_action(block: dict) -> dict:
    """A toolset call of the steps as OpenAI's computer action."""
    name, given = block["name"], block["input"]
    if not block.get("short"):
        return {"type": name, **given}  # `computer NAME JSON`: OpenAI's action as it is
    carried("openai", block)
    if name == "left_click":
        x, y = given["coordinate"]
        return {"type": "click", "button": "left", "x": x, "y": y}
    if name == "type":
        return {"type": "type", "text": given["text"]}
    if name == "key":
        parts = given["text"].split("+")
        return {"type": "keypress", "keys": [openai_key(k) for k in parts if k] or ["+"]}
    return {"type": "screenshot"}


def openai_exchange(n: int, exchange: dict) -> dict:
    """Exchange N of the steps (a Messages answer) as the Responses API's."""
    response = exchange.get("response")
    if "raw" in exchange or not isinstance(response, dict) or response.get("type") != "message":
        return exchange  # `answer` and `raw` are as they are
    if "headers" in exchange:
        return {**openai_exchange(n, {k: v for k, v in exchange.items() if k != "headers"}), "headers": exchange["headers"]}
    output: list[dict] = []
    computer: dict | None = None
    for block in response["content"]:
        if block["type"] == "text":
            computer = None
            output.append({"type": "message", "id": f"msg_{n}_{len(output)}", "role": "assistant", "status": "completed",
                           "content": [{"type": "output_text", "text": block["text"], "annotations": []}]})
            continue
        k = block["id"].rsplit("_", 1)[1]
        if block.get("toolset_name"):
            if computer is None:
                computer = {"type": "computer_call", "id": f"cu_{n}_{k}", "call_id": f"call_{n}_{k}",
                            "status": "completed", "actions": [], "pending_safety_checks": []}
                output.append(computer)
            computer["actions"].append(openai_action(block))
            for c in block.get("safety", []):
                computer["pending_safety_checks"].append({"id": f"cu_sc_{n}_{len(computer['pending_safety_checks'])}", **c})
            continue
        computer = None
        output.append({"type": "function_call", "id": f"fc_{n}_{k}", "call_id": f"call_{n}_{k}", "name": block["name"],
                       "arguments": json.dumps(block["input"]), "status": "completed"})
    tokens_in, tokens_out, cached = tokens_of(response)
    reason = response["stop_reason"]
    answer = {"id": f"resp_{n}", "object": "response", "created_at": 1763632800 + n, "model": OPENAI_MODEL,
              "status": "completed", "output": output,
              "usage": {"input_tokens": tokens_in, "output_tokens": tokens_out, "total_tokens": tokens_in + tokens_out}}
    if cached is not None:
        answer["usage"]["input_tokens_details"] = {"cached_tokens": cached}
    if reason not in ("end_turn", "tool_use"):
        answer["status"] = "incomplete"
        answer["incomplete_details"] = {"reason": "max_output_tokens" if reason == "max_tokens" else reason}
    return {"status": exchange["status"], "response": answer}


def gemini_call(block: dict) -> tuple[str, dict]:
    """A toolset call of the steps as Gemini's desktop function: its name and arguments."""
    name, given = block["name"], block["input"]
    if not block.get("short"):
        return name, dict(given)  # `computer NAME JSON`: Gemini's function as it is
    extra = carried("gemini", block)
    if name == "left_click":
        x, y = given["coordinate"]
        return "click", {"x": x, "y": y}
    if name == "type":
        return "type", {"text": given["text"], **extra}
    if name == "key":
        keys = given["text"]
        return "press_key", {"key": "enter" if keys.lower() in ("return", "enter") else keys}
    return "take_screenshot", {}


def gemini_exchange(n: int, exchange: dict) -> dict:
    """Exchange N of the steps (a Messages answer) as the Interactions API's."""
    response = exchange.get("response")
    if "raw" in exchange or not isinstance(response, dict) or response.get("type") != "message":
        return exchange  # `answer` and `raw` are as they are
    if "headers" in exchange:
        return {**gemini_exchange(n, {k: v for k, v in exchange.items() if k != "headers"}), "headers": exchange["headers"]}
    steps: list[dict] = []
    for block in response["content"]:
        if block["type"] == "text":
            steps.append({"type": "model_output", "content": [{"type": "text", "text": block["text"]}]})
            continue
        k = block["id"].rsplit("_", 1)[1]
        name, arguments = gemini_call(block) if block.get("toolset_name") else (block["name"], dict(block["input"]))
        for c in block.get("safety", []):
            arguments["safety_decision"] = {"decision": c["code"], "explanation": c["message"]}
        steps.append({"type": "function_call", "id": f"fc_{n}_{k}", "name": name, "arguments": arguments})
    tokens_in, tokens_out, cached = tokens_of(response)
    reason = response["stop_reason"]
    calls = any(s["type"] == "function_call" for s in steps)
    status = "requires_action" if calls else "completed"
    if reason not in ("end_turn", "tool_use"):
        status = "incomplete" if reason == "max_tokens" else reason
    answer = {"id": f"int_{n}", "object": "interaction", "status": status, "model": GEMINI_MODEL,
              "created": f"2026-11-30T10:00:{n % 60:02d}Z", "steps": steps,
              "usage": {"total_input_tokens": tokens_in, "total_output_tokens": tokens_out,
                        "total_tokens": tokens_in + tokens_out}}
    if cached is not None:
        answer["usage"]["total_cached_tokens"] = cached
    return {"status": exchange["status"], "response": answer}


def turns(transcript: dict) -> list[list[dict]]:
    """Each exchange's calls, in order, as the Messages API's (a Responses answer's function calls
    named as they are, its computer actions the toolset's; an interaction's function calls so, the
    desktop environment's the toolset's): none for one that is neither."""
    out = []
    exchanges = transcript.get("exchanges")
    for exchange in exchanges if isinstance(exchanges, list) else []:
        response = exchange.get("response") if isinstance(exchange, dict) else None
        steps = response.get("steps") if isinstance(response, dict) else None
        if isinstance(steps, list):
            out.append([{"type": "tool_use", "name": s.get("name"), "input": s.get("arguments") if isinstance(s.get("arguments"), dict) else {},
                         **({"toolset_name": "computer"} if s.get("name") in GEMINI_FUNCTIONS else {})}
                        for s in steps if isinstance(s, dict) and s.get("type") == "function_call"])
            continue
        output = response.get("output") if isinstance(response, dict) else None
        if isinstance(output, list):
            calls = []
            for item in output:
                if not isinstance(item, dict):
                    continue
                if item.get("type") == "function_call":
                    try:
                        given = json.loads(item.get("arguments") or "{}")
                    except ValueError:
                        given = {}
                    calls.append({"type": "tool_use", "name": item.get("name"), "input": given if isinstance(given, dict) else {}})
                elif item.get("type") == "computer_call":
                    calls.extend({"type": "tool_use", "name": a.get("type"), "toolset_name": "computer", "input": a}
                                 for a in item.get("actions") or [] if isinstance(a, dict))
            out.append(calls)
            continue
        content = response.get("content") if isinstance(response, dict) else None
        out.append([b for b in content if isinstance(b, dict) and b.get("type") == "tool_use"] if isinstance(content, list) else [])
    return out


def faults(transcript: dict, targets: list[tuple[str, bool | None]] | None = None) -> list[str]:
    """The calls of `transcript` that the runner answers with an error, one line each: what a run
    on it tells its model alone, so that its person finds it only in the vendor's log
    (crates/salsa-edge/src/runner/anthropic.rs: `several_turn`, `ask_args`, `wait_args`).
    `targets` is the run's, in its order, each one's name and whether it is a desktop (None: not
    known); with none, only what is wrong on any run. Nothing here is a judgement of the rest: a
    call these rules pass may still fail."""
    targets = targets or []
    several = len(targets) > 1
    out: list[str] = []

    def whole(value, least: int, most: int | None) -> bool:
        return isinstance(value, int) and not isinstance(value, bool) and value >= least and (most is None or value <= most)

    for n, calls in enumerate(turns(transcript)):
        for call in calls:
            name = call.get("name")
            given = call.get("input") if isinstance(call.get("input"), dict) else {}
            if call.get("toolset_name") is not None:
                continue  # the computer's: on the desktop in use, with no target

            def fault(why: str) -> None:
                out.append(f"answer {n}'s {name}: {why}")

            if several and (name in TERMINAL_TOOLS or name in (ASK_TOOL, USE_DESKTOP, WAIT_TOOL)):
                # A terminal's tool is on an SSH host, use_desktop on a desktop, ask_person and
                # wait_for on either.
                wanted = None if name in (ASK_TOOL, WAIT_TOOL) else name == USE_DESKTOP
                may = [t for t, d in targets if wanted is None or d is None or d == wanted]
                known = wanted is not None and all(d is not None for _, d in targets)
                kind = "targets" if not known else "desktops" if wanted else "SSH hosts"
                among = f"one of the run's {kind} ({', '.join(may)})" if may else f"one of the run's {kind}, and it has none"
                target = given.get("target")
                if target is None:
                    fault(f"a run over several targets takes each step's target, {among}: add `on TARGET` after the step")
                elif target not in may:
                    fault(f"its target {target!r} isn't {among}")
            if name == ASK_TOOL:
                if given.get("kind") not in ASK_KINDS:
                    fault(f"its kind {given.get('kind')!r} is none of {', '.join(ASK_KINDS)}")
                reason = given.get("reason")
                if not isinstance(reason, str) or not reason.strip() or len(reason.strip().encode()) > MAX_REASON_BYTES:
                    fault(f"its reason is 1 to {MAX_REASON_BYTES} bytes of words for the person")
                if given.get("wait_seconds") is not None and not whole(given["wait_seconds"], *ASK_WAIT_S):
                    fault(f"its wait_seconds {given['wait_seconds']!r} isn't a whole number from {ASK_WAIT_S[0]} to {ASK_WAIT_S[1]}")
            if name == MESSAGE_TOOL:
                to, text, link = given.get("to"), given.get("text"), given.get("link")
                if not isinstance(to, str) or "@" not in to or not 3 <= len(to) <= 320:
                    fault(f"its to {to!r} isn't a Salsa user's email")
                if not isinstance(text, str) or not text.strip() or len(text) > MAX_MESSAGE:
                    fault(f"its text is 1 to {MAX_MESSAGE} characters")
                if link is not None and not (isinstance(link, str) and link.startswith("https://")):
                    fault(f"its link {link!r} isn't an https URL")
            if name == WAIT_TOOL:
                # The target it checks: the run's one, or in a run over several the one it names.
                where, on_desktop = (targets[0] if len(targets) == 1 else (None, None))
                if several:
                    where = given.get("target")
                    on_desktop = dict(targets).get(where)
                if len(calls) > 1:
                    fault("a wait is its turn's only call: no `+` beside it")
                what = given.get("what")
                if not isinstance(what, str) or not 1 <= len(" ".join(what.split())) <= MAX_WHAT:
                    fault(f"what it waits for is 1 to {MAX_WHAT} characters")
                if given.get("check_every") is not None and not whole(given["check_every"], *CHECK_EVERY_S):
                    fault(f"its check_every {given['check_every']!r} isn't a whole number of seconds from "
                          f"{CHECK_EVERY_S[0]} to {CHECK_EVERY_S[1]}")
                if given.get("until") is not None and not whole(given["until"], 1, None):
                    fault(f"its until {given['until']!r} isn't a whole number of seconds, 1 or more")
                command = given.get("command")
                if command is not None and on_desktop:
                    fault(f"{where} is a desktop, where Salsa looks at the screen: a wait there has no command")
                elif command is not None and not (isinstance(command, str) and command.strip() and len(command) <= MAX_COMMAND):
                    fault(f"its command is a shell command of 1 to {MAX_COMMAND} characters (`with command '\"test -e f\"'`: "
                          f"a JSON string)")
                elif command is None and on_desktop is False:
                    fault(f"{where} is an SSH host, where a wait runs a command until it exits 0: add "
                          f"`with command '\"test -e FILE\"'` after the step")
    return out


def main(argv: list[str]) -> int:
    out = None
    vendor = "anthropic"
    while argv[:1] in (["--out"], ["--vendor"]):
        if len(argv) < 2:
            print(f"transcript.py: {argv[0]} {'FILE' if argv[0] == '--out' else 'VENDOR'}", file=sys.stderr)
            return 2
        if argv[0] == "--out":
            out = argv[1]
        else:
            vendor = argv[1]
        argv = argv[2:]
    if not argv or argv[0] in ("-h", "--help"):
        print(__doc__, file=sys.stderr)
        return 0 if argv else 2
    try:
        text = json.dumps(build(argv, vendor), indent=1) + "\n"
    except StepError as e:
        print(f"transcript.py: {e}", file=sys.stderr)
        return 2
    if out is None:
        sys.stdout.write(text)
    else:
        with open(out, "w", encoding="utf-8") as f:
            f.write(text)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
