// The one form that starts a run, which
// the runs view and home's task box both draw: a skill when the person has some and its inputs, a
// target and the task, Start, and under More options the others it is also on and a provider (when
// there is more than one: the one there is, else the first, is chosen). Home heads it "What should an agent do?", and its
// tiles' Give a task chooses their target here (`preset`), the focus going to the task (with no
// provider, to the sentence that says who sets one up). Once a run starts, "Started a run on T" links
// to its agent panel, and the focus stays on Start, for another task.
//
// Target and Also on are target pickers (runs/target-picker.tsx): they
// search the server as the person types, their recent targets first, so that the form reads one
// page of targets, not the whole inventory. A skill that names targets offers only those of them the
// person may use, each asked for alone (`target_get`) as it is chosen.
//
// When nothing can start, it says what to do next in one sentence: with no target, who gives them
// (an admin is offered Add a connection); with no provider, who sets one up (an admin is offered Add
// a provider). On home, a person with no target sees no task box at all: the targets' own empty
// state says it there.

import { ApiError, type ProviderList, type Run, type Skill, type Target } from '@salsa/api';
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { askOnClick } from '../admin/ask.ts';
import { api, fieldErrors, isCode, messageOf } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { Field, TextArea } from '../ds/field.tsx';
import { Select } from '../ds/select.tsx';
import { t } from '../messages/index.ts';
import { useWanted } from '../intent.ts';
import { href } from '../routes.ts';
import { Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { sentence, tooLong } from '../workspace/agent-model.ts';
import { refresh } from '../confirms/waiting.ts';
import { startedInstead } from './once.ts';
import { type Refusal, type StartForm, awaitStart, doubt, draftOf, keep, sayRefused, showForm, start as startOnce } from './draft.ts';
import { type ChoicesRead, readChoices, takeEarlyChoices, usableTargets } from './choices.ts';
import { MicrophoneButton } from './microphone.tsx';
import { newTask } from './new-task.ts';
import { TargetPicker, TargetsPicker } from './target-picker.tsx';
import { takeStart } from '../skills/handoff.ts';
import { inputErrorsNow, inputFaults, lostTargets, runRequest } from '../skills/model.ts';

/** The person's target when they have one alone, else ''. */
function onlyTarget(read: ChoicesRead | undefined): string {
  return read?.targets.length === 1 && !read.more ? (read.targets[0]?.name ?? '') : '';
}

/** A skill's key among the reads of its targets: its name and version. */
const keyOf = (k: Skill) => `${k.name}@${k.version}`;

type Choices = { readonly state: 'loading' } | ({ readonly state: 'ready' } & ChoicesRead);

/** What the form says: a sentence, or the run it started, or that an earlier Start began, which link
 * to its agent panel. */
type Said = string | { readonly started: Run } | { readonly why: string; readonly run: string; readonly target: string };

type RunErrors = { readonly target?: string; readonly also?: string; readonly task?: string; readonly skill?: string; readonly inputs?: Readonly<Record<string, string>> };

/** The id of the first field of the form that `errors` says is wrong, in the page's order. */
function firstWrong(errors: RunErrors, inputs: readonly string[]): string | null {
  if (errors.skill !== undefined) return 'app-runs-new-skill';
  if (errors.target !== undefined) return 'app-runs-new-target';
  if (errors.also !== undefined) return 'app-runs-new-also';
  const input = inputs.find((name) => errors.inputs?.[name] !== undefined);
  if (input !== undefined) return `app-runs-new-input-${input}`;
  if (errors.task !== undefined) return 'app-runs-new-task';
  return null;
}

/** Why a Start brought no run, in a sentence: the server's own words when the request is at fault.
 * With no answer of the server's own to it, or to the same Start before (the connection broke, a
 * proxy gave up, or it failed on the way), the run may have started: started again, it is that run,
 * unless the server is from before keys. */
function refusal(e: unknown): Refusal {
  const left = doubt();
  if (left !== 'none') return { why: t(left === 'safe' ? 'runs.unsure' : 'runs.unsure.unsafe'), unsure: true };
  const run = startedInstead(e);
  if (run !== null) return { why: t('runs.kept.other'), unsure: true, run };
  if (!(e instanceof ApiError)) return { why: messageOf(e), unsure: false };
  if (e.status === 413) return { why: t('agent.text.large'), unsure: false };
  const detail = e.errors?.[0]?.detail ?? (e.status === 400 ? e.detail : '');
  return { why: detail.trim() === '' ? messageOf(e) : sentence(detail), unsure: false };
}

export interface NewRunProps {
  /** Where it is drawn: the runs view (the default), or home's task box. */
  readonly place?: 'runs' | 'home';
  /** A target to give the task to (home's Give a task): each new `n` chooses it, and the focus goes
   * to the task. */
  readonly preset?: { readonly target: string; readonly n: number } | null;
  /** Told each run this form started, by its id (the runs view doesn't announce those). */
  readonly onStarted?: ((id: string) => void) | undefined;
}

/** Start a run: a skill with its inputs, or none; a target, a provider and the task.
 * The skills are read again when one is chosen and when the server refuses a run from one, so that
 * a skill changed or removed meanwhile is offered as it is now. A skill that works on none of the
 * person's targets (it names only others', or one that is gone) is never left chosen with nothing
 * to choose under Target: None is chosen, and Skill says why. */
export function NewRun({ place = 'runs', preset = null, onStarted }: NewRunProps) {
  const { user } = useContext(User);
  const admin = user.state === 'ready' && user.me.admin;
  // Home's box takes the reads asked as the page started on home (runs/choices.ts): with their
  // answer there already, its first picture is the form or what it says instead, not Loading.
  const [early] = useState(() => (place === 'home' ? takeEarlyChoices() : null));
  const [choices, setChoices] = useState<Choices>(() => (early?.value === undefined ? { state: 'loading' } : { state: 'ready', ...early.value }));
  // What they typed here or on the other page and didn't start (runs/draft.ts).
  const [had] = useState(() => draftOf(user.state === 'ready' ? user.me.id : ''));
  // A person's only target needs no choosing.
  const [target, setTarget] = useState(() => had.draft.target || onlyTarget(early?.value));
  // The run's other targets, in the list's order.
  const [also, setAlso] = useState<readonly string[]>(had.draft.also);
  // A name left in Also on's field, not added: Start refuses it there rather than go without it.
  const [alsoTyped, setAlsoTyped] = useState('');
  const [more, setMore] = useState(false);
  // The runs view's form is one row (the target, the task, Start) until the person is in it or it
  // holds what they wrote: then More options shows under it, and stays. (The task's help is a
  // screen reader's, as on home: shown on the first press in the form, it moved the button pressed.)
  const [used, setUsed] = useState(() => place === 'home' || had.draft.task !== '' || had.draft.skill !== '' || had.draft.also.length > 0);
  const [provider, setProvider] = useState(() => had.draft.provider || (early?.value?.providers[0]?.name ?? ''));
  const [task, setTask] = useState(had.draft.task);
  // Why the microphone brought no words, said under the task.
  const [heard, setHeard] = useState<string | null>(null);
  // The skill it starts from, by name ('' for none), and its inputs as typed.
  const [skillName, setSkillName] = useState(had.draft.skill);
  // The targets of a skill that names some that the person may use (as read when it was chosen),
  // by the skill's name and version.
  const [allowed, setAllowed] = useState<{ readonly key: string; readonly targets: readonly Target[] } | null>(null);
  const chosen = useRef('');
  chosen.current = skillName;
  const [values, setValues] = useState(had.draft.values);
  const [errors, setErrors] = useState<RunErrors>({});
  const [status, setStatus] = useState<Said>(had.why);
  const [busy, setBusy] = useState(had.starting);
  // The field to move the focus to once it is shown (one the skill read again gained).
  const [focusNext, setFocusNext] = useState<string | null>(null);
  const skillsAsked = useRef(0);
  const providersAsked = useRef(0);
  // The target Give a task chose while no run could start (no provider): chosen once one is.
  const givenWaiting = useRef<string | null>(null);
  // The same, as the page shows it: the sentence that says who sets a provider up names the target,
  // and an admin's Set up a provider is the main action, so that the press is seen to have done something.
  const [given, setGiven] = useState<string | null>(null);
  // Once the providers go from none to some with the focus in the sentence that said so: the form
  // that replaces it takes the focus (this render's, so that it sees the form as it is now).
  const back = useRef(() => {});

  const failed = (e: unknown) => {
    setStatus(messageOf(e));
  };

  // Asked as the form is placed, not after its first frame, unless they were
  // as the page started (home's): home's first picture waits for them.
  useLayoutEffect(() => {
    let live = true;
    if (early?.value === undefined)
      (early?.promise ?? readChoices()).then(
        (read) => {
          if (!live) return;
          setChoices({ state: 'ready', ...read });
          setProvider((was) => (read.providers.some((p) => p.name === was) ? was : (read.providers[0]?.name ?? '')));
          setTarget((was) => was || onlyTarget(read));
        },
        (e: unknown) => live && failed(e),
      );
    return () => {
      live = false;
      skillsAsked.current++;
      providersAsked.current++;
    };
  }, []);

  /** Reads the providers again (one set up or removed meanwhile, in another tab); `then` has them,
   * the newest answer only. The chosen one stays while it is listed. With none left, the focus in
   * the form goes to the sentence that says who sets one up; with some again, the focus in that
   * sentence (or its Add a provider) goes to the form in its place. */
  const readProviders = (then?: (items: ProviderList['items']) => void) => {
    const seq = ++providersAsked.current;
    api.providerList().then(
      ({ items, speech }) => {
        if (seq !== providersAsked.current) return;
        // Asked before the sentence goes, with the focus in it.
        const inSentence = document.getElementById('app-runs-new-no-provider')?.contains(document.activeElement) ?? false;
        setChoices((was) => (was.state === 'ready' ? { ...was, providers: items, speech } : was));
        setProvider((was) => (items.some((p) => p.name === was) ? was : (items[0]?.name ?? '')));
        if (items.length === 0 && document.getElementById('app-runs-new')?.contains(document.activeElement)) setFocusNext('app-runs-new-no-provider');
        if (then !== undefined) then(items);
        else if (items.length > 0 && inSentence) back.current();
        if (items.length > 0) {
          givenWaiting.current = null;
          setGiven(null);
        }
      },
      (e: unknown) => seq === providersAsked.current && failed(e),
    );
  };

  // Back in a tab the person left (to set up a provider, say): the providers as they are now.
  useEffect(() => {
    if (choices.state !== 'ready') return;
    const seen = () => document.visibilityState === 'visible' && readProviders();
    document.addEventListener('visibilitychange', seen);
    return () => document.removeEventListener('visibilitychange', seen);
  }, [choices.state]);

  // The palette's New task: the focus to the form's first field once it is
  // drawn, on the runs view.
  useWanted('new-task', place === 'runs' && choices.state === 'ready', newTask);

  useLayoutEffect(() => {
    if (focusNext === null) return;
    const next = document.getElementById(focusNext);
    if (next !== null) next.focus();
    setFocusNext(null);
  }, [focusNext]);

  const skill = choices.state === 'ready' ? (choices.skills.find((k) => k.name === skillName) ?? null) : null;
  /** The targets a run from `k` may start on: null for any of the person's; those `k` names that
   * they may use, once read (none until then). */
  const allowedFor = (k: Skill | null): readonly Target[] | null => {
    if (k === null || k.targets.length === 0) return null;
    return allowed?.key === keyOf(k) ? allowed.targets : [];
  };
  const only = allowedFor(skill);

  // Give a task on home: its target is chosen, unless the skill chosen doesn't work on it (then none
  // is, and the status says so), and the focus goes to the task. A target not on the first page the
  // form read (Show more's, or added since) is asked for alone.
  const give = (name: string) => {
    if (choices.state !== 'ready') return;
    const pick = () => {
      // The skill unchosen, by its name: one that names targets, not this one.
      const unset = skill !== null && skill.targets.length > 0 && !skill.targets.includes(name) ? skill.name : null;
      if (unset !== null) {
        setSkillName('');
        setValues({});
      }
      setErrors({});
      setStatus(unset === null ? '' : t('runs.new.skill.not-on', { name: unset, target: name }));
      setTarget(name);
      setAlso((was) => was.filter((a) => a !== name));
      setFocusNext('app-runs-new-task');
    };
    if (choices.targets.some((x) => x.name === name)) {
      pick();
      return;
    }
    // Not on the first page the form read: asked for alone.
    api.targetGet(name).then(pick, (e: unknown) => {
      if (!isCode(e, 404)) {
        failed(e);
        return;
      }
      setStatus(t('runs.new.target.gone', { target: name }));
      document.getElementById('app-runs-new-target')?.focus();
    });
  };
  back.current = () => {
    const name = givenWaiting.current;
    if (name !== null) give(name);
    else setFocusNext(target !== '' ? 'app-runs-new-task' : 'app-runs-new-target');
  };
  const presetDone = useRef(0);
  useEffect(() => {
    if (preset === null || preset.n === presetDone.current || choices.state !== 'ready') return;
    presetDone.current = preset.n;
    const name = preset.target;
    // No run can start (no provider, once read again: one may have been set up since): the sentence
    // that says who sets one up takes the focus, and with it the view; the target is chosen once a
    // provider is.
    if (choices.providers.length > 0) give(name);
    else
      readProviders((items) => {
        if (items.length > 0) {
          give(name);
          return;
        }
        givenWaiting.current = name;
        setGiven(name);
        setFocusNext('app-runs-new-no-provider');
      });
  }, [preset, choices.state]);

  /** Reads the skills again; `then` has them, the newest answer only. A failure leaves the list as it is. */
  const readSkills = (then: (skills: readonly Skill[] | null) => void) => {
    const seq = ++skillsAsked.current;
    api.skillList().then(
      (l) => {
        if (seq !== skillsAsked.current) return;
        setChoices((was) => (was.state === 'ready' ? { ...was, skills: l.items } : was));
        then(l.items);
      },
      () => {
        if (seq !== skillsAsked.current) return;
        then(null);
      },
    );
  };

  /** A target not among `usable` (a skill's, null for any) is no longer a choice. */
  const narrow = (usable: readonly Target[] | null) => {
    if (usable === null) return;
    const names = usable.map((x) => x.name);
    setTarget((was) => (names.includes(was) ? was : ''));
    setAlso((was) => was.filter((a) => names.includes(a)));
  };

  /** Why no run of the person's starts from `k`, when it works on none of their targets (`usable`,
   * those of its targets they may use). */
  const unusable = (k: Skill, usable: readonly Target[] | null): string | null => {
    if (usable === null || usable.length > 0) return null;
    return t('runs.new.skill.no-target', { name: k.name, targets: k.targets.join(', ') });
  };

  /** Reads which of the targets `k` names the person may use (null: it names none), keeps them as
   * its own while it is chosen, and gives them to `then`; a failure says so. */
  const readAllowed = (k: Skill, then: (usable: readonly Target[] | null) => void) => {
    if (k.targets.length === 0) {
      then(null);
      return;
    }
    usableTargets(k.targets).then((usable) => {
      if (chosen.current !== k.name) return;
      setAllowed({ key: keyOf(k), targets: usable });
      then(usable);
    }, failed);
  };

  /** The skill `name` is not, or no longer, one the person may use: None is chosen, and the form
   * says so (`detail`). */
  const gone = (name: string, skills: readonly Skill[], detail: string) => {
    if (chosen.current !== name) return;
    setSkillName('');
    setValues({});
    narrow(null);
    // With no skill left, Skill isn't shown: the status says it.
    if (skills.length > 0) {
      setErrors({ skill: detail });
      setFocusNext('app-runs-new-skill');
    } else {
      setErrors({});
      setStatus(detail);
    }
  };

  /** Chooses the skill `value` names, or None (''); `started`: from its Start a task, which has its
   * one target chosen too (never in the form, where the person may be choosing one meanwhile). */
  const choose = (value: string, started = false) => {
    setSkillName(value);
    setValues({});
    setErrors({});
    // What was said about the skill chosen before (Give a task unchose it) isn't about this one.
    setStatus('');
    const known = choices.state === 'ready' ? choices.skills : [];
    // Its targets narrow the choice once read (with the skill read again): one that works on none of
    // the person's targets is unchosen then, and the target chosen stays.
    if (value === '') return;
    readSkills((fresh) => {
      if (chosen.current !== value) return;
      // Not read again (the network): the skill as the form has it.
      const skills = fresh ?? known;
      const now = skills.find((k) => k.name === value) ?? null;
      if (now === null) {
        if (fresh !== null) gone(value, fresh, t('runs.new.skill.gone', { name: value }));
        return;
      }
      readAllowed(now, (usable) => {
        const why = unusable(now, usable);
        if (why !== null) gone(value, skills, why);
        else {
          narrow(usable);
          if (started && usable?.length === 1) setTarget(usable[0]!.name);
        }
      });
    });
  };

  // The skill of what was being written, read again as when it was chosen: its inputs stay.
  useEffect(() => {
    if (choices.state !== 'ready' || had.draft.skill === '' || chosen.current !== had.draft.skill) return;
    choose(had.draft.skill);
    setValues(had.draft.values);
    setStatus(had.why);
  }, [choices.state]);

  // A skill's Start a task (the Skills page) chooses it here.
  useEffect(() => {
    if (place !== 'runs' || choices.state !== 'ready') return;
    const name = takeStart();
    if (name === null) return;
    chosen.current = name;
    // Another task than the one that was being written.
    setTask('');
    choose(name, true);
    setFocusNext('app-runs-new-skill');
  }, [choices.state]);

  const start = () => {
    // What an earlier Start said (a run started, a skill changed meanwhile) isn't this one's.
    setStatus('');
    const text = task.trim();
    // A skill that works on none of the person's targets: there is no target to choose.
    const why = skill === null ? null : unusable(skill, allowed?.key === keyOf(skill) ? allowed.targets : null);
    if (skill !== null && why !== null && choices.state === 'ready') {
      gone(skill.name, choices.skills, why);
      return;
    }
    const faults = skill === null ? [] : inputFaults(skill, values);
    const inputErrors = Object.fromEntries(
      faults.map((f) => [f.name, f.fault === 'empty' ? t('runs.new.input.required', { name: f.name }) : t('runs.new.input.long', { name: f.name, count: f.length })]),
    );
    // A task over the server's limit is said here, with the limit, not as its 413.
    const long = tooLong(text);
    const missing: RunErrors = {
      ...(target === '' ? { target: t('runs.new.target.required') } : {}),
      ...(alsoTyped === '' ? {} : { also: t('picker.unadded', { typed: alsoTyped }) }),
      ...(faults.length > 0 ? { inputs: inputErrors } : {}),
      ...(text === '' && skill === null ? { task: t('agent.task.required') } : {}),
      ...(long === null ? {} : { task: t('agent.text.long', long) }),
    };
    setErrors(missing);
    // The focus goes to the first field to fix, which says what is wrong.
    const wrong = firstWrong(missing, skill?.inputs ?? []);
    if (wrong !== null) {
      document.getElementById(wrong)?.focus();
      return;
    }
    setBusy(true);
    const where = others.length === 0 ? { target } : { targets: [target, ...others] };
    awaitStart(startOnce(runRequest(text, where, skill, values, provider), (request) => api.runCreate(request)), { skill, values, targets: [target, ...others] }, refusal);
  };

  // The answer to a Start: this form's, or one that the other page's form sent before it went.
  const others = also.filter((a) => a !== target);
  const says = useRef<HTMLParagraphElement>(null);
  const answers: StartForm = {
    started: (made) => {
      // First, so that the run's arrival in the lists isn't announced as another's.
      onStarted?.(made.id);
      setBusy(false);
      setTask('');
      setValues({});
      setAlso([]);
      // The words link to its agent panel; the focus stays on Start, for another task.
      setStatus({ started: made });
      refresh();
    },
    refused: (e, { skill: sent, values: typed, targets }) => {
      setBusy(false);
      const fields = fieldErrors(e);
      const on = (name: string) => fields.find((f) => f.name === name)?.detail;
      const targetError = on('/target') ?? on('/targets/0') ?? on('/targets');
      const alsoError = fields.find((f) => /^\/targets\/[1-9]/.test(f.name))?.detail;
      const taskError = on('/task') ?? on('/provider') ?? (isCode(e, 413) ? t('agent.text.large') : undefined);
      const skillError = on('/skill') ?? on('/inputs');
      // A provider removed meanwhile: the list as it is now, to choose another from.
      if (on('/provider') !== undefined) readProviders();
      // Each input's own error, by its name (`/inputs/NAME`).
      const server = Object.fromEntries(fields.filter((f) => f.name.startsWith('/inputs/')).map((f) => [f.name.slice('/inputs/'.length), f.detail]));
      const fieldsWrong: RunErrors = {
        ...(targetError === undefined ? {} : { target: targetError }),
        ...(alsoError === undefined ? {} : { also: alsoError }),
        ...(taskError === undefined ? {} : { task: taskError }),
      };
      /** The errors against `now`, the skill as the form shows it, the focus to the first. With
       * `read` (the skill read again), an input it no longer has isn't said: it isn't sent again.
       * `lost` are the run's targets that `now` no longer works on, which the form unchose:
       * Target says so, whatever the server refused (an input, when it looked no further). */
      const show = (now: Skill | null, read: boolean, lost: readonly string[]) => {
        const placed = now === null ? { errors: {}, unplaced: Object.entries(server).map(([n, d]) => `${n}: ${d}`) } : inputErrorsNow(now, typed, server, (name) => t('runs.new.input.required', { name }));
        const { also: _, ...rest } = fieldsWrong;
        const shown: RunErrors = {
          ...(now !== null && lost.length > 0 ? { ...rest, target: t('runs.new.target.lost', { name: now.name, targets: lost.join(', ') }) } : fieldsWrong),
          ...(skillError === undefined || now !== null ? {} : { skill: skillError }),
          ...(Object.keys(placed.errors).length > 0 ? { inputs: placed.errors } : {}),
        };
        setErrors(shown);
        const changed = now !== null && sent !== null && now.version !== sent.version;
        const said = [...(changed ? [t('runs.new.skill.changed', { name: now.name, version: now.version })] : []), ...(read ? [] : placed.unplaced.map(sentence))];
        if (said.length > 0) setStatus(said.join(' '));
        setFocusNext(firstWrong(shown, now?.inputs ?? []));
      };
      if (fields.length > 0 && sent !== null) {
        // A run from a skill refused: the skill may have changed or gone meanwhile.
        readSkills((fresh) => {
          if (chosen.current !== sent.name) return;
          const now = fresh === null ? sent : (fresh.find((k) => k.name === sent.name) ?? null);
          if (now === null) {
            gone(sent.name, fresh ?? [], t('runs.new.skill.gone', { name: sent.name }));
            return;
          }
          readAllowed(now, (usable) => {
            // Changed to targets the person has none of: there is nothing left to choose.
            const why = unusable(now, usable);
            if (why !== null) {
              gone(sent.name, fresh ?? [now], why);
              return;
            }
            narrow(usable);
            show(now, fresh !== null, usable === null ? [] : lostTargets(now, usable, targets));
          });
        });
      } else if (fields.length > 0 || isCode(e, 413)) show(null, false, []);
      // No field's fault (the most runs one person may have going): the server's own reason.
      else {
        const said = refusal(e);
        setStatus(said.run === undefined ? said.why : { why: said.why, run: said.run, target: targets[0]! });
        // The lists beside it show the run, if it started.
        if (said.unsure) refresh();
        // Beside a form out of the window nobody reads it: over the page too.
        // (Empty, the status has no box: the heading over it stands where it will.)
        const box = says.current;
        const at = (box === null || box.getClientRects().length > 0 ? box : (box.previousElementSibling ?? box))?.getBoundingClientRect();
        if (at === undefined || at.bottom <= 0 || at.top >= innerHeight) sayRefused(said);
      }
    },
  };
  useLayoutEffect(() => {
    showForm(answers);
    keep({ target, also, provider, skill: skillName, values, task });
  });
  useLayoutEffect(() => () => showForm(null), []);

  const home = place === 'home';
  // Also on is offered once a target is chosen and there are others; what is chosen or typed in it,
  // or said of it, keeps More options open.
  const canAlso = choices.state === 'ready' && target !== '' && (only === null ? choices.targets.length > 1 || choices.more : only.length > 1);
  const moreHeld = also.length > 0 || alsoTyped !== '' || errors.also !== undefined;
  const none = choices.state === 'ready' && choices.targets.length === 0;
  // On home, a person with no target has no task box: the targets' empty state says what to do.
  if (home && none) return null;
  return (
    <section id="app-runs-new" class={`inbox-section runs-new${home ? ' home-task' : ''}`} data-testid="app-runs-new" aria-labelledby="app-runs-new-heading">
      <h2 id="app-runs-new-heading">{t(home ? 'home.task.title' : 'runs.new.title')}</h2>
      <p ref={says} role="status" class="admin-status" data-testid="app-runs-new-status">
        {typeof status === 'string' ? (
          status
        ) : 'why' in status ? (
          <>
            {status.why}{' '}
            <a href={href({ view: 'session', target: status.target, focus: 'agent', run: status.run })} data-testid="app-runs-new-earlier">
              {t('runs.kept.look')}
            </a>
          </>
        ) : (
          <>
            <a href={href({ view: 'session', target: status.started.target, focus: 'agent', run: status.started.id })} data-testid="app-runs-new-started">
              {t('runs.new.started', { target: status.started.targets.join(', ') })}
            </a>
            .
          </>
        )}
      </p>
      {choices.state === 'loading' && <Loading />}
      {none && (
        <p data-testid="app-runs-new-no-target">
          {t(admin ? 'runs.new.no-target.admin' : 'runs.new.no-target')}{' '}
          {admin && (
            <a href={href({ view: 'admin-new', from: null })} data-testid="app-runs-new-add-target">
              {t('runs.new.add-target')}
            </a>
          )}
        </p>
      )}
      {choices.state === 'ready' && !none && choices.providers.length === 0 && (
        <p id="app-runs-new-no-provider" tabIndex={-1} data-testid="app-runs-new-no-provider">
          {given !== null ? t(admin ? 'runs.new.no-provider.given.admin' : 'runs.new.no-provider.given', { target: given }) : t(admin ? 'agent.no-provider.admin' : 'agent.no-provider')}{' '}
          {admin && (
            // It opens Model providers' Set up a provider there.
            <a href={href({ view: 'admin-providers' })} onClick={askOnClick('provider')} {...(home ? { class: `ds-button small${given !== null ? ' primary' : ''}` } : {})} data-testid="app-runs-new-add-provider">
              {t('runs.new.add-provider')}
            </a>
          )}
        </p>
      )}
      {choices.state === 'ready' && choices.providers.length === 0 && (
        <p class="runs-new-own">
          <a href={href({ view: 'mine' })} data-testid="app-runs-new-own-agent">
            {t('runs.new.own-agent')}
          </a>
        </p>
      )}
      {choices.state === 'ready' && choices.providers.length > 0 && choices.targets.length > 0 && (
        <form
          class={`agent-form runs-form${home ? ' home-task-form' : ''}`}
          onFocusIn={() => setUsed(true)}
          onSubmit={(e) => {
            e.preventDefault();
            start();
          }}
        >
          {choices.skills.length > 0 && (
            <Select
              id="app-runs-new-skill"
              label={t('runs.new.skill')}
              description={t('runs.new.skill.help')}
              value={skillName}
              onChange={choose}
              error={errors.skill}
              choices={[{ value: '', label: t('runs.new.skill.none') }, ...choices.skills.map((k) => ({ value: k.name, label: `${k.name}: ${k.description}` }))]}
            />
          )}
          {skill?.inputs.map((name) => (
            <Field
              key={`${skill.name}/${name}`}
              id={`app-runs-new-input-${name}`}
              label={name}
              value={values[name] ?? ''}
              onInput={(value) => setValues((was) => ({ ...was, [name]: value }))}
              error={errors.inputs?.[name]}
              required
            />
          ))}
          <TargetPicker
            id="app-runs-new-target"
            testId="app-runs-new-target"
            label={t('runs.new.target')}
            value={target}
            onChoose={(value) => {
              setTarget(value);
              setAlso((was) => was.filter((a) => a !== value));
            }}
            error={errors.target}
            first={choices.targets}
            more={choices.more}
            only={only}
          />
          <TextArea
            id="app-runs-new-task"
            label={skill === null ? t('runs.new.task') : t('runs.new.task.more')}
            description={t('agent.task.help')}
            value={task}
            onInput={(value) => {
              setTask(value);
              setHeard(null);
            }}
            error={errors.task ?? heard ?? undefined}
            rows={home ? 3 : 1}
          />
          {choices.speech && (
            <div>
              <MicrophoneButton field="app-runs-new-task" onSaid={setHeard} testId="app-runs-new-mic" />
            </div>
          )}
          <div>
            <Button variant="primary" type="submit" busy={busy} testId="app-runs-new-start">
              {t('agent.start')}
            </Button>
          </div>
          {/* What few tasks need: its other targets, and which provider when there are several. */}
          {used && (canAlso || choices.providers.length > 1) && (
            <details
              class="runs-form-more"
              open={more || moreHeld}
              data-testid="app-runs-new-more"
              onToggle={(e) => {
                // What is chosen in it keeps it open: closed, it would hide where the run goes.
                if (!e.currentTarget.open && moreHeld) e.currentTarget.open = true;
                else setMore(e.currentTarget.open);
              }}
            >
              <summary data-testid="app-runs-new-more-toggle">
                {t('runs.new.more')}
              </summary>
              <div class="runs-form-more-fields">
              {canAlso && (
                <TargetsPicker
                  id="app-runs-new-also"
                  testId="app-runs-new-also"
                  legend={t('runs.new.also')}
                  values={also}
                  onChange={(values) => {
                    setAlso(values);
                    // What was said of Also on isn't about the list as it is now.
                    setErrors(({ also: _, ...rest }) => rest);
                  }}
                  onTyped={setAlsoTyped}
                  error={errors.also}
                  first={choices.targets}
                  more={choices.more}
                  only={only}
                  exclude={[target]}
                />
              )}
              {choices.providers.length > 1 && (
                <Select
                  id="app-runs-new-provider"
                  label={t('agent.provider')}
                  value={provider}
                  onChange={setProvider}
                  choices={choices.providers.map((p) => ({ value: p.name, label: t('agent.provider.choice', { name: p.name, model: p.model }) }))}
                />
              )}
              </div>
            </details>
          )}
        </form>
      )}
    </section>
  );
}
