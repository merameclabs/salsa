// Skills (`/app/skills`, the banner's Skills), in the person's views' chunk: the tasks a person
// taught Salsa in writing (`skill_list`), each a card with its description, inputs, targets, who it
// is shared with and its version; New skill (the page header's, and the empty list's; a dialog: its name, description, instructions in
// Markdown, inputs and targets, and for an admin the roles it is shared with, `skill_put` with
// `If-None-Match: *`); Change (the same dialog, by the tag the list read: its version counts up);
// Delete (a dialog, Cancel focused: `skill_delete`); Give a task (Runs' New task, with the skill
// chosen). The dialog's first part has the provider's model write (`skill_draft`): the skill from the
// person's own words, or again from what they say should change, from their answers to what the model
// asked, and from a run of it that went wrong (an ended run's Improve the skill). What it changed is
// listed, and Undo puts the words back; nothing is saved until they save. A skill changed before
// has its earlier versions there (`skill_versions`): one chosen fills in the fields, what changes is
// listed the same way, and saving it is a new version. A skill the person may not change (shared with
// a role of theirs) has neither. A run starts from one in Runs' New task. A skill taught by
// demonstration (a desktop's Teach a skill) comes here as the
// model's draft (handoff.ts), and opens New skill with it, to read, edit and save.
//
// - **Words** are data: a skill's name, description and instructions are shown as text, never as
//   markup.
// - **The keyboard:** after a save, the focus goes to the skill's Change; after a removal, to New
//   skill. The dialog's fields are a form: Enter in a one-line field saves. A save the dialog or
//   the server refuses puts the focus on the first field that is wrong, which says why.
// - **More options** holds the targets and, for an admin, the roles: folded for a new skill, open
//   when the skill or a draft names any, and opened when one of them is refused.
// - **What is wrong is said in the app's words:** the dialog checks the names and lengths the
//   server would refuse (its messages are the API's: a rule as a regex), and a target the server
//   says the person may not use is named under Targets.

import type { Skill, SkillVersion } from '@salsa/api';
import { shown } from '@salsa/client';
import { useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'preact/hooks';

import { useAsked } from '../admin/ask.ts';
import { api, fieldErrors, isCode, messageOf, notFound } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { ConfirmDialog, Dialog } from '../ds/dialog.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { Field, TextArea } from '../ds/field.tsx';
import { graduationCap, play, plus } from '../ds/icons.ts';
import { Select } from '../ds/select.tsx';
import { t } from '../messages/index.ts';
import { NAME, splitOnce } from '../names.ts';
import { go } from '../navigate.ts';
import { href } from '../routes.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { when } from '../when.ts';
import { sentence } from '../workspace/agent-model.ts';
import { type Drafted, type Improving, type KeptEdit, handStart, heldEdit, keepEdit, takeDraft, takeImproving } from './handoff.ts';
import { INPUT, LIMITS, aboutOf, firstOf, lineChanges, longOf, wrongNames } from './model.ts';
import { useWriter } from './provider.tsx';

/** What the dialog edits: a new skill (a draft's, or empty), or one to change. */
type Editing = { readonly skill: Skill | null; readonly draft?: Drafted | null; readonly after?: Improving | null; readonly kept?: KeptEdit };

type Lists =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'ready'; readonly skills: readonly Skill[] };

function byTestId(id: string): HTMLElement | null {
  return document.querySelector<HTMLElement>(`[data-testid="${CSS.escape(id)}"]`);
}

export function SkillsView() {
  const { user } = useContext(User);
  const admin = user.state === 'ready' && user.me.admin;
  const me = user.state === 'ready' ? user.me.id : null;
  const [lists, setLists] = useState<Lists>({ state: 'loading' });
  const [status, setStatus] = useState('');
  const [removing, setRemoving] = useState<Skill | null>(null);
  // The dialog: a new skill (null; from a demonstration's draft), or
  // one to change.
  const [editing, setEditing] = useState<Editing | null>(() => {
    const draft = takeDraft();
    return draft === null ? null : { skill: null, draft };
  });
  const [focusNext, setFocusNext] = useState<string | null>(null);
  // The page header's New skill (the shell's) opens the dialog.
  useAsked('skill', () => setEditing({ skill: null }));
  const asked = useRef(0);
  // A run's skill to improve: its dialog opens once the skills are read.
  const [improving, setImproving] = useState<Improving | null>(takeImproving);
  useEffect(() => {
    if (improving === null || lists.state !== 'ready') return;
    setImproving(null);
    const skill = lists.skills.find((k) => k.name === improving.skill);
    if (skill === undefined) setStatus(t('skills.gone', { name: improving.skill }));
    else if (!skill.editable) setStatus(t('skills.improve.locked', { name: skill.name }));
    else setEditing({ skill, after: improving });
  }, [improving, lists]);

  // Changes a sign-in came between: their dialog opens again with them, once the skills are read.
  const [kept, setKept] = useState<KeptEdit | null>(heldEdit);
  useEffect(() => {
    if (kept === null || lists.state !== 'ready' || editing !== null) return;
    setKept(null);
    setEditing({ skill: lists.skills.find((k) => k.name === kept.skill && k.editable) ?? null, draft: kept.draft, after: kept.after, kept });
  }, [kept, lists, editing]);

  const load = () => {
    const seq = ++asked.current;
    api.skillList().then(
      (list) => {
        if (seq === asked.current) setLists({ state: 'ready', skills: list.items });
      },
      (e: unknown) => {
        if (seq !== asked.current) return;
        setLists((shown) => (shown.state === 'ready' ? shown : { state: 'error', message: messageOf(e) }));
      },
    );
  };
  useEffect(load, []);

  useLayoutEffect(() => {
    if (focusNext === null) return;
    const next = byTestId(focusNext);
    if (next !== null) {
      next.focus();
      setFocusNext(null);
    }
  }, [focusNext, lists]);

  /** A skill that is there no more: its card goes at once, and the button a dialog gave the focus
   * back to with it, so the focus goes to New skill. */
  const gone = (name: string, said: 'skills.gone' | 'skills.removed') => {
    setStatus(t(said, { name }));
    setLists((shown) => (shown.state !== 'ready' ? shown : { ...shown, skills: shown.skills.filter((x) => x.name !== name) }));
    setFocusNext('app-skills-add');
  };

  const failed = (name: string, e: unknown) => {
    if (notFound(e)) gone(name, 'skills.gone');
    else if (isCode(e, 412)) setStatus(t('skills.stale', { name }));
    else setStatus(messageOf(e));
    load();
  };

  const ready = lists.state === 'ready' ? lists : null;
  const empty = ready !== null && ready.skills.length === 0;
  return (
    <>
      <p role="status" data-testid="app-skills-status" class="admin-status skills-status">
        {status}
      </p>
      {lists.state === 'loading' && <Loading />}
      {lists.state === 'error' && <ErrorState message={lists.message} onRetry={load} />}
      {empty && (
        <EmptyState
          icon={graduationCap}
          testId="app-skills-empty"
          text={t('skills.empty')}
          hint={t('skills.empty.hint')}
          action={
            <Button icon={plus} testId="app-skills-empty-add" onClick={() => setEditing({ skill: null })}>
              {t('skills.add')}
            </Button>
          }
        />
      )}
      {ready !== null && !empty && (
        <>
          <ul class="confirm-list" data-testid="app-skills-list" aria-label={t('skills.list')}>
            {ready.skills.map((s) => (
              <li key={s.name}>
                <SkillCard skill={s} mine={s.owner === me} onChange={() => setEditing({ skill: s })} onRemove={() => setRemoving(s)} />
              </li>
            ))}
          </ul>
          <p class="view-text" data-testid="app-skills-show">
            {t('skills.show')}
          </p>
        </>
      )}
      <ConfirmDialog
        id="app-skills-remove"
        item={removing}
        title={(s) => t('skills.remove.title', { name: s.name })}
        message={() => t('skills.remove.message')}
        confirm={t('skills.remove.confirm')}
        variant="primary"
        onCancel={() => setRemoving(null)}
        onConfirm={(s) =>
          api.skillDelete(s.name, { ifMatch: s.etag }).then(
            () => {
              setRemoving(null);
              gone(s.name, 'skills.removed');
              load();
            },
            (e: unknown) => {
              setRemoving(null);
              failed(s.name, e);
            },
          )
        }
      />
      <EditDialog
        editing={editing}
        admin={admin}
        onClose={() => setEditing(null)}
        onSaved={(s, created) => {
          setEditing(null);
          setStatus(t(created ? 'skills.added' : 'skills.changed', { name: s.name }));
          setFocusNext(`app-skills-change-${s.name}`);
          load();
        }}
        onFailed={(name, e) => {
          setEditing(null);
          failed(name, e);
        }}
      />
    </>
  );
}

function SkillCard({ skill, mine, onChange, onRemove }: { readonly skill: Skill; readonly mine: boolean; readonly onChange: () => void; readonly onRemove: () => void }) {
  const heading = `app-skill-${skill.name}-name`;
  // What a run of it asks for, where it may work, and who else has it: only what there is to say.
  const about = [
    ...(skill.inputs.length === 0 ? [] : [t('skills.inputs', { inputs: skill.inputs.join(', ') })]),
    skill.targets.length === 0 ? t('skills.targets.any') : t('skills.targets', { targets: skill.targets.join(', ') }),
    ...(skill.roles.length === 0 ? [] : [t('skills.shared', { roles: skill.roles.join(', ') })]),
  ];
  return (
    <article class="confirm-card skill-card" data-testid="app-skills-skill" data-skill={skill.name} aria-labelledby={heading}>
      <div class="skill-card-words">
        <h2 id={heading} data-testid="app-skills-skill-name">
          {skill.name}
        </h2>
        <p data-testid="app-skills-skill-description">{skill.description}</p>
        <p class="skill-card-about" data-testid="app-skills-skill-about">
          {about.join(' · ')}
        </p>
        <p class="skill-card-about" data-testid="app-skills-skill-version">
          {t('skills.version', { version: skill.version, when: when(skill.updated_at) })}
          {!mine && (
            <>
              {' · '}
              <span data-testid="app-skills-skill-owner">{t('skills.owner', { name: skill.owner_name ?? skill.owner })}</span>
            </>
          )}
        </p>
      </div>
      <div class="confirm-buttons">
        <Button
          size="small"
          icon={play}
          testId={`app-skills-start-${skill.name}`}
          label={t('skills.start.label', { name: skill.name })}
          onClick={() => {
            handStart(skill.name);
            go(href({ view: 'runs' }));
          }}
        >
          {t('skills.start')}
        </Button>
        {skill.editable && (
          <>
            <Button variant="quiet" size="small" testId={`app-skills-change-${skill.name}`} label={t('skills.change.label', { name: skill.name })} onClick={onChange}>
              {t('skills.change')}
            </Button>
            <Button variant="quiet" size="small" testId={`app-skills-remove-${skill.name}`} label={t('skills.remove.label', { name: skill.name })} onClick={onRemove}>
              {t('skills.remove')}
            </Button>
          </>
        )}
      </div>
    </article>
  );
}

/** The dialog's fields, in its order: the focus goes to the first that is wrong. */
const FIELDS = ['name', 'description', 'instructions', 'inputs', 'targets', 'roles'] as const;
type Key = (typeof FIELDS)[number];
type Errors = Partial<Record<Key, string>>;
/** The fields' texts, names with spaces between them. */
type Texts = Readonly<Record<Key, string>>;
/** The fields a rewrite writes, and with its targets those an earlier version has. */
const WRITTEN = ['description', 'instructions', 'inputs'] as const;
const KEPT = [...WRITTEN, 'targets'] as const;
type Before = Pick<Texts, (typeof WRITTEN)[number]> & Partial<Texts>;

function pick<K extends Key>(texts: Texts, keys: readonly K[]): Pick<Texts, K> {
  return Object.fromEntries(keys.map((key) => [key, texts[key]])) as Pick<Texts, K>;
}

function textsOf(from: Partial<Skill> | SkillVersion | Drafted | null): Texts {
  const texts = (key: Key) => [((from ?? {}) as Partial<Record<Key, string | readonly string[]>>)[key] ?? ''].flat().join(' ');
  return Object.fromEntries(FIELDS.map((key) => [key, texts(key)])) as Texts;
}

/** A new skill, or a change to one: the first field has the focus. */
function EditDialog({ editing, admin, onClose, onSaved, onFailed }: {
  readonly editing: Editing | null;
  readonly admin: boolean;
  readonly onClose: () => void;
  readonly onSaved: (s: Skill, created: boolean) => void;
  readonly onFailed: (name: string, e: unknown) => void;
}) {
  const first = useRef<HTMLInputElement>(null);
  const told = useRef<HTMLTextAreaElement>(null);
  const current = editing?.skill ?? null;
  const [texts, setTexts] = useState(() => textsOf(null));
  const [name, description, instructions] = [texts.name.trim(), texts.description.trim(), texts.instructions.trim()];
  const [inputs, targets, roles] = [splitOnce(texts.inputs), splitOnce(texts.targets), splitOnce(texts.roles)];
  const [errors, setErrors] = useState<Errors>({});
  const [busy, setBusy] = useState(false);
  // More options (the targets, and for an admin the roles): open when the skill or the draft has
  // either, and whenever one of them is refused. The field to put the focus on, once it shows.
  const [more, setMore] = useState(false);
  const [wrong, setWrong] = useState<Key | null>(null);
  useLayoutEffect(() => {
    if (wrong === null) return;
    document.getElementById(`app-skills-edit-${wrong}`)?.focus();
    setWrong(null);
  }, [wrong]);
  /** A field's own: what was wrong with it is no longer said once it is changed. */
  const field = (key: Key) => ({
    id: `app-skills-edit-${key}`,
    value: texts[key],
    onInput: (value: string) => {
      setTexts((was) => ({ ...was, [key]: value }));
      setErrors(({ [key]: _, ...rest }) => rest);
    },
    error: errors[key],
    errorAlert: true,
  });
  const draft = editing?.draft ?? null;
  const after = editing?.after ?? null;
  // What the person tells the model, what it asked them, and the words before its last rewrite.
  const [words, setWords] = useState('');
  const [questions, setQuestions] = useState<readonly string[]>([]);
  const [answers, setAnswers] = useState<readonly string[]>([]);
  const [said, setSaid] = useState('');
  const [before, setBefore] = useState<Before | null>(null);
  // What the skill said before its changes, and the version of it in the fields ('': none).
  const [earlier, setEarlier] = useState<readonly SkillVersion[]>([]);
  const [chosen, setChosen] = useState('');
  const writer = useWriter(editing, 'app-skills-edit-provider', setSaid);
  const writing = useRef(0);
  useLayoutEffect(() => {
    writing.current++;
    setWords('');
    setQuestions(draft?.questions ?? []);
    setAnswers([]);
    setSaid(after !== null && current !== null && after.version < current.version ? t('skills.improve.newer', { had: after.version, version: current.version }) : '');
    setBefore(null);
    setEarlier([]);
    setChosen('');
    const start = textsOf(current ?? draft);
    setTexts(start);
    setMore(start.targets !== '' || start.roles !== '');
    setWrong(null);
    setErrors({});
    setBusy(false);
    const kept = editing?.kept;
    if (kept !== undefined) {
      setWords(kept.words);
      setQuestions(kept.questions);
      setAnswers(kept.answers);
      const now = textsOf(current);
      // What they hadn't changed is as the skill has it now.
      setTexts((current === null ? kept.texts : Object.fromEntries(FIELDS.map((key) => [key, kept.texts[key] === kept.from[key] ? now[key] : kept.texts[key]]))) as Texts);
      if (current !== null) setBefore(pick(now, KEPT));
      if (kept.texts.targets !== '' || kept.texts.roles !== '') setMore(true);
      setSaid(
        kept.skill !== null && current === null
          ? t('skills.kept.gone', { name: kept.skill })
          : current !== null && current.version !== kept.version
            ? t('skills.kept.newer', { name: current.name, version: current.version })
            : t('skills.kept'),
      );
    }
    return () => {
      if (editing !== null) keepEdit(null);
    };
  }, [editing]);
  // What a sign-in gives back (kept.ts), as it is typed.
  useLayoutEffect(() => {
    if (editing === null) return;
    const from = textsOf(current ?? draft);
    const typed = draft !== null || words !== '' || answers.some((a) => a !== '') || FIELDS.some((key) => texts[key] !== from[key]);
    keepEdit(typed ? { skill: current?.name ?? null, version: current?.version ?? 0, from, texts, words, questions, answers, draft, after } : null);
  });
  useEffect(() => {
    if (current === null || current.version === 1) return;
    let live = true;
    api.skillVersions(current.name).then(
      ({ items }) => live && setEarlier(items),
      (e: unknown) => live && setSaid(messageOf(e)),
    );
    return () => {
      live = false;
    };
  }, [editing]);

  /** Fills the fields in with an earlier version, or with the skill as it is now (''). */
  const bring = (version: string) => {
    const now = textsOf(current);
    const found = earlier.find((v) => String(v.version) === version);
    setChosen(version);
    setTexts((was) => ({ ...was, ...pick(found === undefined ? now : textsOf(found), KEPT) }));
    setBefore(found === undefined ? null : pick(now, KEPT));
    if (found !== undefined && found.targets.length > 0) setMore(true);
    setErrors({});
    setSaid(found === undefined ? '' : t('skills.earlier.back', { version }));
  };

  /** Says what is wrong, with the focus on the first field that is. */
  const refuse = (found: Errors) => {
    setErrors(found);
    if (found.targets !== undefined || found.roles !== undefined) setMore(true);
    setWrong(firstOf(FIELDS, found));
  };

  const about = aboutOf(questions, answers, words);
  const rewriting = instructions !== '';

  /** Has the model write the skill, or write it again, from what the person says. */
  const write = () => {
    // A run tells by itself where it went wrong, when they say nothing.
    if (about === '' && !(rewriting && after !== null)) {
      setSaid(t('skills.say'));
      document.getElementById(questions.length > 0 ? 'app-skills-edit-answer-0' : 'app-skills-edit-about')?.focus();
      return;
    }
    const long = longOf(about, LIMITS.about);
    if (long !== null) {
      setSaid(long);
      return;
    }
    const seq = ++writing.current;
    setBusy(true);
    setSaid(t('skills.writing'));
    const skill = {
      name,
      description,
      instructions,
      inputs: inputs.filter((n) => INPUT.test(n)),
      targets: targets.filter((n) => NAME.test(n)),
    };
    api.skillDraft({ ...(about === '' ? {} : { about }), ...writer.body, ...(rewriting ? { skill } : {}), ...(rewriting && after !== null ? { run: after.run } : {}) }).then(
      (answer) => {
        if (seq !== writing.current) return;
        setBusy(false);
        if (answer.draft === null) {
          setSaid(t('skills.trouble', { why: sentence(answer.trouble ?? '') }));
          return;
        }
        const d = answer.draft;
        setTexts((was) => ({ ...textsOf(d), name: was.name.trim() || d.name, targets: was.targets, roles: was.roles }));
        setErrors({});
        setBefore(rewriting ? pick(texts, WRITTEN) : null);
        setQuestions(answer.questions);
        setAnswers([]);
        setWords('');
        setSaid(t('skills.written'));
      },
      (e: unknown) => {
        if (seq !== writing.current) return;
        setBusy(false);
        setSaid(t('skills.trouble', { why: sentence(fieldErrors(e)[0]?.detail ?? messageOf(e)) }));
      },
    );
  };
  // What saving changes: of a saved skill, all that differs from it; of a new one, the rewrite's.
  const base: Before = before === null ? texts : current === null ? before : textsOf(current);
  const lines = useMemo(() => lineChanges(base.instructions, texts.instructions), [base.instructions, texts.instructions]);
  const none = t('skills.changes.none');
  const changed = [
    ...([['description', 'skills.description'], ['inputs', 'skills.inputs.label'], ['targets', 'skills.targets.label'], ['roles', 'skills.roles']] as const).flatMap(([key, label]) => {
      const [was, now] = [(base[key] ?? texts[key]).trim(), texts[key].trim()];
      return was === now ? [] : [t('skills.changes.field', { field: t(label), was: was || none, now: now || none })];
    }),
    ...lines.map(({ kind, line }) => t(`skills.changes.${kind}`, { line })),
  ];

  const save = () => {
    if (about !== '') {
      setSaid(t('skills.about.unused'));
      byTestId('app-skills-edit-write')?.focus();
      return;
    }
    const found: Errors = {};
    if (current === null && !NAME.test(name)) found.name = t('skills.name.invalid');
    for (const [key, text] of [['description', description], ['instructions', instructions]] as const) {
      const wrong = text === '' ? t('skills.required') : longOf(text, LIMITS[key]);
      if (wrong !== null) found[key] = wrong;
    }
    const names = (key: 'inputs' | 'targets' | 'roles', typed: readonly string[], rule: RegExp) => {
      const wrong = wrongNames(typed, rule, LIMITS[key]);
      if (wrong !== null) found[key] = 'bad' in wrong ? t(key === 'inputs' ? 'skills.inputs.invalid' : 'skills.names.invalid', { name: wrong.bad }) : t('skills.names.many', { most: wrong.most });
    };
    names('inputs', inputs, INPUT);
    names('targets', targets, NAME);
    if (admin) names('roles', roles, NAME);
    if (Object.keys(found).length > 0) {
      refuse(found);
      return;
    }
    setErrors({});
    setBusy(true);
    const body = {
      description,
      instructions,
      inputs,
      targets,
      // Only an admin shares a skill: a person's write leaves its roles as they are.
      ...(admin ? { roles } : {}),
    };
    const target = current?.name ?? name;
    api.skillPut(target, body, current === null ? { ifNoneMatch: '*' } : { ifMatch: current.etag }).then(
      (s) => onSaved(s, current === null),
      (e: unknown) => {
        setBusy(false);
        if (current === null && isCode(e, 412)) {
          refuse({ name: t('skills.name.exists', { name: target }) });
          return;
        }
        if (current !== null && (isCode(e, 412) || notFound(e))) {
          onFailed(target, e);
          return;
        }
        const at: Errors = {};
        const fields = fieldErrors(e);
        // The targets the server says the person may not use (`/targets/N`), by their names.
        const unusable = fields.flatMap((f) => targets[Number(/^\/targets\/(\d+)$/.exec(f.name)?.[1])] ?? []);
        if (unusable.length > 0) at.targets = t('skills.targets.unusable', { names: unusable.join(', ') });
        for (const f of fields) {
          const key = FIELDS.find((k) => f.name.startsWith(k === 'name' ? k : `/${k}`));
          if (key !== undefined) at[key] ??= key === 'name' ? t('skills.name.invalid') : sentence(f.detail);
        }
        refuse(Object.keys(at).length > 0 ? at : { [current === null ? 'name' : 'description']: messageOf(e) });
      },
    );
  };

  return (
    <Dialog
      id="app-skills-edit-dialog"
      open={editing !== null}
      title={current === null ? t('skills.new.title') : t('skills.change.title', { name: current.name })}
      message={<p data-testid="app-skills-edit-text">{draft === null ? t('skills.new.text') : t('skills.new.drafted', { target: draft.targets.join(', ') })}</p>}
      onClose={onClose}
      initialFocus={after === null ? first : told}
      buttons={
        <>
          <Button variant="primary" type="submit" form="app-skills-edit-form" busy={busy} testId="app-skills-save">
            {current === null ? t('skills.create') : t('skills.save')}
          </Button>
          <Button busy={busy} testId="app-skills-cancel" onClick={onClose}>
            {t('skills.cancel')}
          </Button>
        </>
      }
    >
      <form
        id="app-skills-edit-form"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          if (!busy) save();
        }}
      >
        {!writer.none && (
          <div class="admin-section">
            {questions.length > 0 && <p data-testid="app-skills-edit-questions">{t('skills.questions')}</p>}
            {questions.map((q, i) => (
              <TextArea
                key={q}
                id={`app-skills-edit-answer-${i}`}
                testId="app-skills-edit-answer"
                label={q}
                value={answers[i] ?? ''}
                onInput={(value) => setAnswers((was) => questions.map((_, k) => (k === i ? value : (was[k] ?? ''))))}
                rows={2}
              />
            ))}
            <TextArea
              id="app-skills-edit-about"
              label={t(after !== null ? 'skills.about.run' : rewriting ? 'skills.about.change' : 'skills.about.new')}
              description={t('skills.about.help')}
              value={words}
              onInput={setWords}
              inputRef={told}
              rows={3}
            />
            {writer.select}
            <div class="confirm-buttons">
              <Button testId="app-skills-edit-write" busy={busy} onClick={write}>
                {t(rewriting ? 'skills.rewrite' : 'skills.write')}
              </Button>
              {before !== null && (
                <Button
                  testId="app-skills-edit-undo"
                  busy={busy}
                  onClick={() => {
                    setTexts({ ...texts, ...before });
                    // Of a rewrite of an earlier version: that version is in the fields again, and what it changes.
                    const back = before.targets === undefined && chosen !== '';
                    setBefore(back ? pick(textsOf(current), KEPT) : null);
                    setChosen(back ? chosen : '');
                    setSaid(t('skills.undone'));
                    document.getElementById('app-skills-edit-about')?.focus();
                  }}
                >
                  {t('skills.undo')}
                </Button>
              )}
            </div>
          </div>
        )}
        {/* As the dialog closes, the versions read for the skill it had are still held: none without it. */}
        {current !== null && earlier.length > 0 && (
          <Select
            id="app-skills-edit-earlier"
            label={t('skills.earlier')}
            value={chosen}
            disabled={busy}
            onChange={bring}
            choices={[
              { value: '', label: t('skills.earlier.now', { version: current.version }) },
              ...earlier.map((v) => ({ value: String(v.version), label: t('skills.version', { version: v.version, when: when(v.written_at) }) })),
            ]}
          />
        )}
        <p role="status" class="admin-status" data-testid="app-skills-edit-said">
          {said}
        </p>
        {changed.length > 0 && (
          <details open class="skill-changes" data-testid="app-skills-edit-changes">
            <summary data-testid="app-skill-changes-show">{t('skills.changes')}</summary>
            <ul>
              {changed.map((line, i) => (
                <li key={i}>{shown(line)}</li>
              ))}
            </ul>
          </details>
        )}
        {current === null && (
          <Field
            {...field('name')}
            label={t('skills.name')}
            description={t('skills.name.help')}
            inputRef={first}
            required
          />
        )}
        <Field
          {...field('description')}
          label={t('skills.description')}
          description={t('skills.description.help')}
          {...(current === null ? {} : { inputRef: first })}
          required
        />
        <TextArea
          {...field('instructions')}
          label={t('skills.instructions')}
          description={t('skills.instructions.help')}
          rows={10}
        />
        <Field
          {...field('inputs')}
          label={t('skills.inputs.label')}
          description={t('skills.inputs.help')}
        />
        <details class="providers-more" data-testid="app-skills-edit-more" open={more} onToggle={(e) => setMore((e.currentTarget as HTMLDetailsElement).open)}>
          <summary data-testid="app-skills-edit-more-summary">{t('admin.section.more')}</summary>
          <div>
            <Field
              {...field('targets')}
              label={t('skills.targets.label')}
              description={t('skills.targets.help')}
            />
            {admin && (
              <Field
                {...field('roles')}
                label={t('skills.roles')}
                description={t('skills.roles.help')}
              />
            )}
          </div>
        </details>
      </form>
    </Dialog>
  );
}
