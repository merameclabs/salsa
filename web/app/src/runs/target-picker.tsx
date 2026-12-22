// The target picker: where a person picks a target (the task box's
// Target and Also on, the connector-token dialog's Targets), a field that searches the server as
// they type (`target_list`'s `q`, a pause for the next key first, an older answer dropped), with
// the targets they opened last first (`recent_target_list`, read as it first takes the focus,
// unless their preferences hide recent targets). With nothing typed it offers those and the first
// page of their targets, which its form read already (`first`); a skill's targets (`only`) are all
// it offers when a skill names some. No page reads the whole inventory.
//
// The APG's editable combobox with a list: the focus stays in the field, typing or Down opens the
// list, the arrows move the active option (`aria-activedescendant`), Enter or a click chooses it,
// and a polite status says how many match. Escape closes the list, then puts back what was chosen;
// the focus stays in the field after a choice and after Escape. The list never takes the focus,
// though it scrolls (Chromium makes a scroller a stop of Tab otherwise, and the field's blur hid
// it: the focus fell to <body>). Its value is the name in the field: a name typed in full is chosen
// as the person leaves the field (or presses Enter), and one that is no target of theirs is said
// there at once (`typedName`: one the picker read, else `target_get`). In `adding` mode (a list of
// targets) a choice adds it, and the field empties for the next: `TargetsPicker` shows the chosen
// ones, each with Remove. Only a target listed is added: Enter on a name typed in full during a
// search adds it once the answer lists it, and a name that matches nothing adds nothing. A name left
// in the field (Tab, a click elsewhere) is added as Target's is chosen (listed, else asked of the
// server), or said at the field; what is left there unadded, its form is told (`onTyped`), and
// refuses to be sent with it, so that it never reads as chosen while the form goes without it.

import type { Target } from '@salsa/api';
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { api, isCode } from '../api.ts';
import { Notes, describedBy } from '../ds/field.tsx';
import { t } from '../messages/index.ts';
import { Prefs } from '../preferences.ts';
import { FOUND_LIMIT, type Pickable, type PickOption, pickOptions, searchTerm, typedName } from './target-options.ts';

export interface TargetPickerProps {
  /** The field's id; its list is `${id}-list`. */
  readonly id: string;
  /** The field's test id; its list's is `${testId}-list`, each option's `${testId}-option` (its name
   * as `data-value`), its status's `${testId}-status`. */
  readonly testId: string;
  readonly label: string;
  /** The label for a screen reader alone (a group's legend says what it is for). */
  readonly labelHidden?: boolean;
  readonly description?: string | undefined;
  readonly error?: string | undefined;
  /** The name chosen ('' none); always '' when `adding`. */
  readonly value: string;
  readonly onChoose: (name: string) => void;
  /** The first page of the person's targets, offered with nothing typed. */
  readonly first: readonly Pickable[];
  /** Whether the person has more targets than `first`. */
  readonly more?: boolean;
  /** All it offers (a skill's targets the person may use), or null for any of theirs. */
  readonly only?: readonly Pickable[] | null;
  /** Names it never offers (chosen already). */
  readonly exclude?: readonly string[];
  /** A choice adds it to a list: the field empties for the next. */
  readonly adding?: boolean;
  /** More ids the field's aria-describedby names (a list's own notes). */
  readonly describedByMore?: string | undefined;
  readonly inputRef?: { current: HTMLInputElement | null };
  /** `adding`: the text in the field, not added (trimmed; '' none, and as the field goes). */
  readonly onTyped?: ((text: string) => void) | undefined;
}

// Whether a pointer is down (a press elsewhere, as the field's blur comes): one listener pair for
// every picker, put in place as the first takes the focus.
let pressing = false;
let tracking = false;
function trackPresses() {
  if (tracking) return;
  tracking = true;
  const down = () => {
    pressing = true;
  };
  const up = () => {
    pressing = false;
  };
  window.addEventListener('pointerdown', down, true);
  window.addEventListener('pointerup', up, true);
  window.addEventListener('pointercancel', up, true);
}

export function TargetPicker({ id, testId, label, labelHidden = false, description, error, value, onChoose, first, more = false, only = null, exclude = [], adding = false, describedByMore, inputRef, onTyped }: TargetPickerProps) {
  const { preferences, read } = useContext(Prefs);
  const own = useRef<HTMLInputElement>(null);
  const field = inputRef ?? own;
  const [text, setText] = useState(value);
  const [open, setOpen] = useState(false);
  // The option the person moved to, by name; none: the first.
  const [active, setActive] = useState<string | null>(null);
  const [recent, setRecent] = useState<readonly Pickable[] | null>(null);
  // The server's answer for a term; the last stays shown until the next comes.
  const [found, setFound] = useState<{ readonly term: string; readonly items: readonly Target[]; readonly more: boolean } | null>(null);
  const [failed, setFailed] = useState(false);
  // A name typed and left in the field that is no target of the person's, while the field holds it.
  const [refused, setRefused] = useState<string | null>(null);
  // The name being asked for (`target_get`): an older answer is dropped.
  const asking = useRef<string | null>(null);
  // Enter on a name during its search (adding): added once the answer lists it.
  const pending = useRef<string | null>(null);
  // The text as it is now, for an answer that comes after the render that asked.
  const now = useRef(text);
  now.current = text;

  // The form is told what is left in an adding field unadded, and that nothing is as it goes: as
  // the render commits, so that a press whose blur added the name submits without it.
  useLayoutEffect(() => {
    if (adding) onTyped?.(text.trim());
  }, [text]);
  useLayoutEffect(() => () => onTyped?.(''), []);

  // What is chosen, from outside (Give a task, a skill that unchose it): the field shows it.
  useLayoutEffect(() => {
    if (!adding) setText(value);
  }, [value]);

  const showRecent = read && preferences.recent_targets;
  const askRecent = () => {
    if (recent !== null || !showRecent) return;
    setRecent([]);
    api.recentTargetList().then(
      (list) => setRecent(list.items),
      () => {},
    );
  };

  // The text as it stands, when it is the name chosen, offers everything: the person is looking
  // for another.
  const term = searchTerm(!adding && text === value ? '' : text);
  const searching = only === null && term !== null && term !== '';
  useEffect(() => {
    if (!searching || term === null) return undefined;
    const abort = new AbortController();
    // A pause for the next key, so that a name typed fast is one search.
    const timer = setTimeout(() => {
      api.targetList({ q: term, limit: FOUND_LIMIT }, { signal: abort.signal }).then(
        (list) => {
          setFound({ term, items: list.items, more: list.next_cursor !== null });
          setFailed(false);
        },
        () => {
          if (abort.signal.aborted) return;
          setFound({ term, items: [], more: false });
          setFailed(true);
        },
      );
    }, 100);
    return () => {
      clearTimeout(timer);
      abort.abort();
    };
  }, [searching, term]);

  const loading = searching && found?.term !== term;
  const options: PickOption[] = pickOptions({ term, recent: showRecent ? (recent ?? []) : [], first, found: found?.items ?? [], only, exclude });
  const at = Math.max(0, options.findIndex((o) => o.target.name === active));
  const shown = open && options.length > 0;
  const listId = `${id}-list`;
  const optionId = (i: number) => `${id}-option-${i}`;
  const list = useRef<HTMLUListElement>(null);
  useLayoutEffect(() => {
    if (shown) list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' });
  }, [shown, at, options.length]);

  const closeList = () => {
    setOpen(false);
    setActive(null);
  };
  // A press elsewhere (a button under the field, in the flow): the list closes at the blur, and a
  // name left there is chosen, added or said, which moves what is under the field. So the field's
  // end is held where it was until the press is done. Without it, what was pressed moved under the
  // pointer and its click never came (Make the token, the task, Start).
  const box = useRef<HTMLDivElement>(null);
  // The field's top and height as the press came; null: not held.
  const [held, setHeld] = useState<{ readonly top: number; readonly height: number } | null>(null);
  const hold = () => {
    const el = box.current;
    if (el === null) return;
    const at = el.getBoundingClientRect();
    // At once, before the list goes: a page or dialog scrolled to its end never shrinks, so its
    // scroll never moves what was pressed either.
    el.style.minBlockSize = `${at.height}px`;
    el.style.alignContent = 'start';
    setHeld({ top: at.top, height: at.height });
    const done = () => {
      window.removeEventListener('pointerup', done, true);
      window.removeEventListener('pointercancel', done, true);
      // After the click the press makes, which follows its pointerup.
      setTimeout(() => setHeld(null), 0);
    };
    window.addEventListener('pointerup', done, true);
    window.addEventListener('pointercancel', done, true);
  };
  // Each render while held (a row added above it moved it down): the field ends where it did.
  useLayoutEffect(() => {
    const el = box.current;
    if (el === null) return;
    if (held === null) {
      el.style.minBlockSize = '';
      el.style.alignContent = '';
      return;
    }
    const moved = el.getBoundingClientRect().top - held.top;
    el.style.minBlockSize = `${Math.max(0, held.height - moved)}px`;
  });

  const choose = (name: string) => {
    closeList();
    setText(adding ? '' : name);
    onChoose(name);
  };
  /** The name typed (not adding), chosen when it differs from the one chosen; one that is no target
   * of the person's is said at the field (chosen still, so that Start never runs on the one before). */
  const commit = (): boolean => {
    const typed = text.trim();
    if (typed === value) return false;
    if (typed === '') {
      choose('');
      return true;
    }
    const known = typedName(typed, [first, recent ?? [], found?.items ?? []], only);
    if (known.kind === 'known') {
      choose(known.name);
      return true;
    }
    choose(typed);
    if (known.kind === 'refused') {
      asking.current = null;
      setRefused(typed);
      return true;
    }
    asking.current = typed;
    api.targetGet(known.name).then(
      () => {},
      (e: unknown) => {
        if (asking.current === typed && isCode(e, 404)) setRefused(typed);
      },
    );
    return true;
  };

  /** A name left in an adding field: added when listed, else asked of the server (added if the
   * person may use it); one that is no target of theirs is said at the field, and stays there. */
  const leave = () => {
    const typed = text.trim();
    if (typed === '') return;
    const known = typedName(typed, [first, recent ?? [], found?.items ?? []], only);
    if (known.kind === 'refused') {
      setRefused(typed);
      return;
    }
    // Chosen already (or the run's own target): nothing more to add.
    if (exclude.includes(known.name)) {
      setText('');
      return;
    }
    if (known.kind === 'known') {
      choose(known.name);
      return;
    }
    asking.current = typed;
    api.targetGet(known.name).then(
      (target) => {
        if (asking.current === typed && now.current.trim() === typed) choose(target.name);
      },
      (e: unknown) => {
        if (asking.current === typed && isCode(e, 404)) setRefused(typed);
      },
    );
  };

  // Enter during the search for a name (adding): once it is answered, the name if it is listed.
  useEffect(() => {
    const name = pending.current;
    if (name === null || loading) return;
    pending.current = null;
    if (name !== term) return;
    const exact = options.find((o) => o.target.name === name);
    if (exact !== undefined) choose(exact.target.name);
  }, [found, loading, term]);

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      askRecent();
      if (!open) {
        setOpen(true);
        setActive(e.key === 'ArrowUp' ? (options.at(-1)?.target.name ?? null) : null);
        return;
      }
      if (options.length === 0) return;
      const step = e.key === 'ArrowDown' ? 1 : -1;
      setActive(options[(at + step + options.length) % options.length]?.target.name ?? null);
    } else if (e.key === 'Enter' && !e.isComposing) {
      const option = shown ? options[at] : undefined;
      // While a search is under way, the option moved to; else the name as typed.
      if (option !== undefined && (!loading || active !== null)) {
        e.preventDefault();
        choose(option.target.name);
      } else if (adding) {
        // Only a target listed is added; the form isn't sent by a name typed here.
        if (text.trim() === '') return;
        e.preventDefault();
        const exact = options.find((o) => o.target.name === term);
        if (exact !== undefined) choose(exact.target.name);
        else if (loading) pending.current = term;
      } else if (commit()) e.preventDefault();
    } else if (e.key === 'Escape') {
      // Not the dialog's: Escape closes the list, then puts back what was chosen.
      if (open) {
        e.preventDefault();
        e.stopPropagation();
        setOpen(false);
        setActive(null);
      } else if (text !== (adding ? '' : value)) {
        e.preventDefault();
        e.stopPropagation();
        setText(adding ? '' : value);
      }
    }
  };

  const count = options.length;
  const status = !open
    ? ''
    : loading
      ? t('picker.searching')
      : failed && searching
        ? t('picker.failed')
        : count === 0
          ? term === ''
            ? t('picker.empty')
            : t(adding ? 'picker.none.add' : 'picker.none', { typed: text.trim() })
          : (searching ? found?.more === true : only === null && term === '' && more)
            ? t('picker.more', { count })
            : t('picker.count', { count });

  const said = error ?? (refused !== null && refused === text.trim() ? t(only === null ? 'picker.unknown' : 'picker.unknown.only', { typed: refused }) : undefined);

  return (
    <div class="ds-field target-picker" ref={box}>
      <label for={id} class={labelHidden ? 'visually-hidden' : undefined}>
        {label}
      </label>
      <input
        ref={field}
        id={id}
        type="text"
        role="combobox"
        data-testid={testId}
        aria-expanded={shown ? 'true' : 'false'}
        aria-controls={listId}
        aria-autocomplete="list"
        aria-activedescendant={shown ? optionId(at) : undefined}
        aria-describedby={[describedBy(id, description, said), describedByMore].filter(Boolean).join(' ') || undefined}
        aria-invalid={said !== undefined ? 'true' : undefined}
        autocomplete="off"
        autocapitalize="off"
        spellcheck={false}
        placeholder={t('picker.placeholder')}
        value={text}
        onFocus={() => {
          trackPresses();
          askRecent();
        }}
        onClick={() => {
          askRecent();
          setOpen((was) => !was);
        }}
        onInput={(e) => {
          setText(e.currentTarget.value);
          setRefused(null);
          pending.current = null;
          asking.current = null;
          setActive(null);
          setOpen(true);
          askRecent();
        }}
        onKeyDown={onKeyDown}
        onBlur={() => {
          if (pressing) hold();
          closeList();
          if (adding) leave();
          else commit();
        }}
      />
      <ul
        ref={list}
        id={listId}
        class="target-picker-list"
        role="listbox"
        aria-label={label}
        hidden={!shown}
        // Not a stop of Tab, though it scrolls: Tab goes on to the next field.
        tabIndex={-1}
        data-testid={`${testId}-list`}
        // Its scrollbar too: the focus stays in the field.
        onMouseDown={(e) => e.preventDefault()}
      >
        {shown &&
          options.map((option, i) => (
            <li
              key={option.target.name}
              id={optionId(i)}
              role="option"
              aria-selected={i === at ? 'true' : 'false'}
              data-testid={`${testId}-option`}
              data-value={option.target.name}
              onMouseMove={() => i !== at && setActive(option.target.name)}
              onClick={() => choose(option.target.name)}
            >
              <span class="target-picker-name">{option.target.name}</span>{' '}
              <span class="target-picker-about">
                {[
                  t(`kind.${option.target.kind}`),
                  option.target.host,
                  option.target.group ? t('picker.folder', { folder: option.target.group }) : null,
                  option.recent ? t('picker.recent') : null,
                ]
                  .filter((w) => w !== null && w !== undefined && w !== '')
                  .join(' · ')}
              </span>
            </li>
          ))}
      </ul>
      <p class={open && !shown ? 'target-picker-status' : 'visually-hidden'} role="status" data-testid={`${testId}-status`}>
        {status}
      </p>
      <Notes id={id} description={description} error={said} />
    </div>
  );
}

export interface TargetsPickerProps {
  readonly id: string;
  readonly testId: string;
  readonly legend: string;
  readonly description?: string | undefined;
  readonly error?: string | undefined;
  /** The names chosen, in the order chosen. */
  readonly values: readonly string[];
  readonly onChange: (values: string[]) => void;
  readonly first: readonly Pickable[];
  readonly more?: boolean;
  readonly only?: readonly Pickable[] | null;
  /** Names it never offers besides those chosen (the run's own target). */
  readonly exclude?: readonly string[];
  /** The text left in its field, not added ('' none): the form refuses to be sent with it. */
  readonly onTyped?: ((text: string) => void) | undefined;
}

/** Several targets: the picker adds one at a time, and each one chosen is listed with Remove. The
 * focus after a Remove goes to the next one's Remove, else the previous one's, else the field. */
export function TargetsPicker({ id, testId, legend, description, error, values, onChange, first, more = false, only = null, exclude = [], onTyped }: TargetsPickerProps) {
  const field = useRef<HTMLInputElement>(null);
  const chosenId = `${id}-chosen`;
  const [focusAt, setFocusAt] = useState<number | null>(null);
  useLayoutEffect(() => {
    if (focusAt === null) return;
    setFocusAt(null);
    const removes = document.querySelectorAll<HTMLButtonElement>(`#${chosenId} button`);
    (removes[Math.min(focusAt, removes.length - 1)] ?? field.current)?.focus();
  }, [focusAt]);
  return (
    <fieldset class="ds-radio-group target-picker-group" data-testid={testId}>
      <legend>{legend}</legend>
      {values.length > 0 && (
        <ul id={chosenId} class="target-picker-chosen" aria-label={t('picker.chosen', { legend })} data-testid={`${testId}-chosen`}>
          {values.map((name, i) => (
            <li key={name} data-testid={`${testId}-chosen-target`} data-value={name}>
              <span class="target-picker-name">{name}</span>
              <button
                type="button"
                class="ds-button small"
                aria-label={t('picker.remove.label', { target: name })}
                data-testid={`${testId}-remove`}
                data-value={name}
                onClick={() => {
                  onChange(values.filter((v) => v !== name));
                  setFocusAt(values.length === 1 ? -1 : i);
                }}
              >
                {t('picker.remove')}
              </button>
            </li>
          ))}
        </ul>
      )}
      <TargetPicker
        id={id}
        testId={`${testId}-field`}
        label={t('picker.add.label', { legend })}
        labelHidden
        description={description}
        error={error}
        value=""
        adding
        inputRef={field}
        onTyped={onTyped}
        onChoose={(name) => {
          if (!values.includes(name)) onChange([...values, name]);
        }}
        first={first}
        more={more}
        only={only}
        exclude={[...exclude, ...values]}
      />
    </fieldset>
  );
}
