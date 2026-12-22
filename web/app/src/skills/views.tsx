// Skills (`/app/skills`, the banner's Skills), in the person's views' chunk: the tasks a person
// taught Salsa in writing (`skill_list`), each a card with its description, inputs, targets, who it
// is shared with and its version; New skill (a dialog: its name, description, instructions in
// Markdown, inputs and targets, and for an admin the roles it is shared with, `skill_put` with
// `If-None-Match: *`); Change (the same dialog, by the tag the list read: its version counts up);
// Remove (a dialog, Cancel focused: `skill_delete`). A skill the person may not change (shared with
// a role of theirs) has neither. A run starts from one in Runs' Start a run. A skill taught by
// demonstration (a desktop's Teach a skill) comes here as the
// model's draft (handoff.ts), and opens New skill with it, to read, edit and save.
//
// - **Words** are data: a skill's name, description and instructions are shown as text, never as
//   markup.
// - **The keyboard:** after a save, the focus goes to the skill's Change; after a removal, to New
//   skill. The dialog's fields are a form: Enter in a one-line field saves. A save the dialog or
//   the server refuses puts the focus on the first field that is wrong, which says why.
// - **What is wrong is said in the app's words:** the dialog checks the names and lengths the
//   server would refuse (its messages are the API's: a rule as a regex), and a target the server
//   says the person may not use is named under Targets.

import type { Skill } from '@salsa/api';
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { api, fieldErrors, isCode, messageOf, notFound, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { ConfirmDialog, Dialog } from '../ds/dialog.tsx';
import { Field, TextArea } from '../ds/field.tsx';
import { t } from '../messages/index.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { when } from '../when.ts';
import { sentence } from '../workspace/agent-model.ts';
import { type Drafted, takeDraft } from './handoff.ts';
import { INPUT, LIMITS, NAME, firstOf, lengthOf, namesOf, wrongNames } from './model.ts';

/** What the dialog edits: a new skill (a draft's, or empty), or one to change. */
type Editing = { readonly skill: Skill | null; readonly draft?: Drafted };

type Lists =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'ready'; readonly skills: readonly Skill[] };

function byTestId(id: string): HTMLElement | null {
  return document.querySelector<HTMLElement>(`[data-testid="${CSS.escape(id)}"]`);
}

export function SkillsView() {
  const { user, signedOut: onSignedOut } = useContext(User);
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
  const asked = useRef(0);

  const load = () => {
    const seq = ++asked.current;
    api.skillList().then(
      (list) => {
        if (seq === asked.current) setLists({ state: 'ready', skills: list.items });
      },
      (e: unknown) => {
        if (seq !== asked.current) return;
        if (signedOut(e)) onSignedOut();
        else setLists((shown) => (shown.state === 'ready' ? shown : { state: 'error', message: messageOf(e) }));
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

  const failed = (name: string, e: unknown) => {
    if (signedOut(e)) onSignedOut();
    else if (notFound(e)) {
      setStatus(t('skills.gone', { name }));
      // Its card goes at once, and the button the dialog gave the focus back to with it: the focus
      // goes to New skill, as after a removal.
      setLists((shown) => (shown.state !== 'ready' ? shown : { ...shown, skills: shown.skills.filter((x) => x.name !== name) }));
      setFocusNext('app-skills-add');
    } else if (isCode(e, 412)) setStatus(t('skills.stale', { name }));
    else setStatus(messageOf(e));
    load();
  };

  const ready = lists.state === 'ready' ? lists : null;
  return (
    <>
      <p class="view-text">{t('skills.text')}</p>
      <div class="admin-top">
        <Button variant="primary" testId="app-skills-add" onClick={() => setEditing({ skill: null })}>
          {t('skills.add')}
        </Button>
      </div>
      <p role="status" data-testid="app-skills-status" class="admin-status">
        {status}
      </p>
      {lists.state === 'loading' && <Loading />}
      {lists.state === 'error' && <ErrorState message={lists.message} onRetry={load} />}
      {ready !== null && ready.skills.length === 0 && (
        <p class="view-text" data-testid="app-skills-empty">
          {t('skills.empty')}
        </p>
      )}
      {ready !== null && ready.skills.length > 0 && (
        <ul class="confirm-list" data-testid="app-skills-list" aria-label={t('skills.list')}>
          {ready.skills.map((s) => (
            <li key={s.name}>
              <SkillCard skill={s} mine={s.owner === me} onChange={() => setEditing({ skill: s })} onRemove={() => setRemoving(s)} />
            </li>
          ))}
        </ul>
      )}
      <ConfirmDialog
        id="app-skills-remove"
        item={removing}
        title={(s) => t('skills.remove.title', { name: s.name })}
        message={() => t('skills.remove.message')}
        confirm={t('skills.remove')}
        variant="primary"
        onCancel={() => setRemoving(null)}
        onConfirm={(s) =>
          api.skillDelete(s.name, { ifMatch: s.etag }).then(
            () => {
              setRemoving(null);
              setLists((shown) => (shown.state !== 'ready' ? shown : { ...shown, skills: shown.skills.filter((x) => x.name !== s.name) }));
              setStatus(t('skills.removed', { name: s.name }));
              setFocusNext('app-skills-add');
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
        onSignedOut={onSignedOut}
      />
    </>
  );
}

function SkillCard({ skill, mine, onChange, onRemove }: { readonly skill: Skill; readonly mine: boolean; readonly onChange: () => void; readonly onRemove: () => void }) {
  const heading = `app-skill-${skill.name}-name`;
  return (
    <article class="confirm-card skill-card" data-testid="app-skills-skill" data-skill={skill.name} aria-labelledby={heading}>
      <h2 id={heading} class="run-task" data-testid="app-skills-skill-name">
        {skill.name}
      </h2>
      <p class="view-text" data-testid="app-skills-skill-description">
        {skill.description}
      </p>
      <p class="view-text" data-testid="app-skills-skill-about">
        {skill.inputs.length === 0 ? t('skills.inputs.none') : t('skills.inputs', { inputs: skill.inputs.join(', ') })}
        {' · '}
        {skill.targets.length === 0 ? t('skills.targets.any') : t('skills.targets', { targets: skill.targets.join(', ') })}
        {' · '}
        {skill.roles.length === 0 ? t('skills.shared.none') : t('skills.shared', { roles: skill.roles.join(', ') })}
      </p>
      <p class="view-text" data-testid="app-skills-skill-version">
        {t('skills.version', { version: skill.version, when: when(skill.updated_at) })}
      </p>
      {!mine && (
        <p class="view-text" data-testid="app-skills-skill-owner">
          {t('skills.owner', { name: skill.owner_name ?? skill.owner })}
        </p>
      )}
      {skill.editable && (
        <div class="confirm-buttons">
          <Button testId={`app-skills-change-${skill.name}`} label={t('skills.change.label', { name: skill.name })} onClick={onChange}>
            {t('skills.change')}
          </Button>
          <Button testId={`app-skills-remove-${skill.name}`} label={t('skills.remove.label', { name: skill.name })} onClick={onRemove}>
            {t('skills.remove')}
          </Button>
        </div>
      )}
    </article>
  );
}

/** The dialog's fields, in its order: the focus goes to the first that is wrong. */
const FIELDS = ['name', 'description', 'instructions', 'inputs', 'targets', 'roles'] as const;
type Errors = Partial<Record<(typeof FIELDS)[number], string>>;

/** What is wrong with a field's names, in words: `invalid` names the name the rule refuses. */
function namesError(text: string, rule: RegExp, most: number, invalid: (name: string) => string): string | undefined {
  const wrong = wrongNames(namesOf(text), rule, most);
  if (wrong === null) return undefined;
  return 'bad' in wrong ? invalid(wrong.bad) : t('skills.names.many', { most: wrong.most });
}

/** A new skill, or a change to one: the first field has the focus. */
function EditDialog({ editing, admin, onClose, onSaved, onFailed, onSignedOut }: {
  readonly editing: Editing | null;
  readonly admin: boolean;
  readonly onClose: () => void;
  readonly onSaved: (s: Skill, created: boolean) => void;
  readonly onFailed: (name: string, e: unknown) => void;
  readonly onSignedOut: () => void;
}) {
  const first = useRef<HTMLInputElement>(null);
  const current = editing?.skill ?? null;
  const [name, setName] = useState('');
  const [description, setDescription] = useState('');
  const [instructions, setInstructions] = useState('');
  const [inputs, setInputs] = useState('');
  const [targets, setTargets] = useState('');
  const [roles, setRoles] = useState('');
  const [errors, setErrors] = useState<Errors>({});
  const [busy, setBusy] = useState(false);
  /** Sets a field's value: what was wrong with it is no longer said once it is changed. */
  const edit = (key: keyof Errors, set: (value: string) => void) => (value: string) => {
    set(value);
    setErrors((was) => {
      if (was[key] === undefined) return was;
      const { [key]: _, ...rest } = was;
      return rest;
    });
  };
  const draft = editing?.draft ?? null;
  useLayoutEffect(() => {
    const from = current ?? draft;
    setName(from?.name ?? '');
    setDescription(from?.description ?? '');
    setInstructions(from?.instructions ?? '');
    setInputs(from?.inputs.join(' ') ?? '');
    setTargets(from?.targets.join(' ') ?? '');
    setRoles(current?.roles.join(' ') ?? '');
    setErrors({});
    setBusy(false);
  }, [editing]);

  /** Says what is wrong, with the focus on the first field that is. */
  const refuse = (found: Errors) => {
    setErrors(found);
    const at = firstOf(FIELDS, found);
    if (at !== null) document.getElementById(`app-skills-edit-${at}`)?.focus();
  };

  const save = () => {
    const found: Errors = {};
    const named = name.trim();
    if (current === null && !NAME.test(named)) found.name = t('skills.name.invalid');
    if (description.trim() === '') found.description = t('skills.required');
    else if (lengthOf(description.trim()) > LIMITS.description) found.description = t('skills.description.long', { count: lengthOf(description.trim()) });
    if (instructions.trim() === '') found.instructions = t('skills.required');
    else if (lengthOf(instructions.trim()) > LIMITS.instructions) found.instructions = t('skills.instructions.long', { count: lengthOf(instructions.trim()) });
    const inputsError = namesError(inputs, INPUT, LIMITS.inputs, (bad) => t('skills.inputs.invalid', { name: bad }));
    if (inputsError !== undefined) found.inputs = inputsError;
    const targetsError = namesError(targets, NAME, LIMITS.targets, (bad) => t('skills.targets.invalid', { name: bad }));
    if (targetsError !== undefined) found.targets = targetsError;
    const rolesError = admin ? namesError(roles, NAME, LIMITS.roles, (bad) => t('skills.roles.invalid', { name: bad })) : undefined;
    if (rolesError !== undefined) found.roles = rolesError;
    if (Object.keys(found).length > 0) {
      refuse(found);
      return;
    }
    setErrors({});
    setBusy(true);
    const body = {
      description: description.trim(),
      instructions: instructions.trim(),
      inputs: namesOf(inputs),
      targets: namesOf(targets),
      // Only an admin shares a skill: a person's write leaves its roles as they are.
      ...(admin ? { roles: namesOf(roles) } : {}),
    };
    const target = current?.name ?? named;
    api.skillPut(target, body, current === null ? { ifNoneMatch: '*' } : { ifMatch: current.etag }).then(
      (s) => onSaved(s, current === null),
      (e: unknown) => {
        setBusy(false);
        if (signedOut(e)) {
          onSignedOut();
          return;
        }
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
        const unusable = fields.flatMap((f) => {
          const sent = /^\/targets\/(\d+)$/.exec(f.name);
          const named = sent === null ? undefined : body.targets[Number(sent[1])];
          return named === undefined ? [] : [named];
        });
        if (unusable.length > 0) at.targets = t('skills.targets.unusable', { names: unusable.join(', ') });
        for (const f of fields) {
          if (f.name === 'name') at.name ??= t('skills.name.invalid');
          else if (f.name === '/description') at.description ??= sentence(f.detail);
          else if (f.name === '/instructions') at.instructions ??= sentence(f.detail);
          else if (f.name.startsWith('/inputs')) at.inputs ??= sentence(f.detail);
          else if (f.name.startsWith('/targets')) at.targets ??= sentence(f.detail);
          else if (f.name.startsWith('/roles')) at.roles ??= sentence(f.detail);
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
      initialFocus={first}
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
        {current === null && (
          <Field
            id="app-skills-edit-name"
            label={t('skills.name')}
            description={t('skills.name.help')}
            value={name}
            onInput={edit('name', setName)}
            inputRef={first}
            error={errors.name}
            errorAlert
            required
          />
        )}
        <Field
          id="app-skills-edit-description"
          label={t('skills.description')}
          description={t('skills.description.help')}
          value={description}
          onInput={edit('description', setDescription)}
          {...(current === null ? {} : { inputRef: first })}
          error={errors.description}
          errorAlert
          required
        />
        <TextArea
          id="app-skills-edit-instructions"
          label={t('skills.instructions')}
          description={t('skills.instructions.help')}
          value={instructions}
          onInput={edit('instructions', setInstructions)}
          error={errors.instructions}
          errorAlert
          rows={10}
        />
        <Field
          id="app-skills-edit-inputs"
          label={t('skills.inputs.label')}
          description={t('skills.inputs.help')}
          value={inputs}
          onInput={edit('inputs', setInputs)}
          error={errors.inputs}
          errorAlert
        />
        <Field
          id="app-skills-edit-targets"
          label={t('skills.targets.label')}
          description={t('skills.targets.help')}
          value={targets}
          onInput={edit('targets', setTargets)}
          error={errors.targets}
          errorAlert
        />
        {admin && (
          <Field
            id="app-skills-edit-roles"
            label={t('skills.roles')}
            description={t('skills.roles.help')}
            value={roles}
            onInput={edit('roles', setRoles)}
            error={errors.roles}
            errorAlert
          />
        )}
      </form>
    </Dialog>
  );
}
