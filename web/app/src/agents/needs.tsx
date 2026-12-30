// What a service principal still needs to work on a target (its row's What it needs): an admin picks
// the target, and the server answers a line for each need, in the order to do it
// (`admin_principal_needs`, whose words these are: `salsa principal check` prints the same). Each
// missing thing has its mend beside it, one press away: the roles' dialog with the role in it, after
// which this one checks again, or the page where the rest is set.

import type { AdminPrincipal, AdminPrincipalNeed, AdminPrincipalNeeds } from '@salsa/api';
import { useEffect, useLayoutEffect, useState } from 'preact/hooks';

import { askOnClick } from '../admin/ask.ts';
import { FormDialog, useForm } from '../admin/form.tsx';
import { api } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { useShown } from '../ds/dialog.tsx';
import { StatusPill } from '../ds/pill.tsx';
import { t } from '../messages/index.ts';
import { type Route, href } from '../routes.ts';
import { changeNext } from './providers.tsx';

export interface Asked {
  readonly p: AdminPrincipal;
  /** The target last checked, checked again as the dialog opens; '' for none yet. */
  readonly target: string;
}

/** The most targets offered as the name is typed. */
const OFFERED = 20;

export function NeedsDialog({ asked, onClose, onGrant }: {
  readonly asked: Asked | null;
  readonly onClose: () => void;
  readonly onGrant: (p: AdminPrincipal, role: string, target: string) => void;
}) {
  const name = useShown(asked)?.p.name ?? '';
  const form = useForm('app-agents-needs', { target: asked?.target ?? '' }, asked, true);
  const [answer, setAnswer] = useState<{ readonly target: string; readonly said: AdminPrincipalNeeds } | null>(null);
  const [offered, setOffered] = useState<readonly string[]>([]);
  const typed = form.values.target.trim();

  const check = (target: string) => {
    if (asked === null) return;
    setAnswer(null);
    if (!form.check({ target: target === '' ? t('providers.new.required') : undefined })) return;
    form.setBusy(true);
    api.adminPrincipalNeeds(asked.p.name, { target }).then(
      (said) => {
        form.setBusy(false);
        setAnswer({ target, said });
      },
      (e: unknown) => form.refused(e, () => 'target'),
    );
  };
  useLayoutEffect(() => {
    setAnswer(null);
    if (asked !== null && asked.target !== '') check(asked.target);
  }, [asked]);
  useEffect(() => {
    if (asked === null) return;
    let gone = false;
    api.adminTargetList({ limit: OFFERED, ...(typed === '' ? {} : { q: typed }) }).then(
      (list) => {
        if (!gone) setOffered(list.items.map((item) => item.settings.name));
      },
      () => {},
    );
    return () => {
      gone = true;
    };
  }, [asked === null, typed]);

  const mend = (need: AdminPrincipalNeed, target: string) => {
    const what = need.mend?.do;
    const of = need.mend?.with ?? '';
    if (what === undefined || asked === null) return null;
    if (what === 'grant_role') {
      return (
        <Button size="small" testId={`app-agents-needs-mend-${need.what}`} onClick={() => onGrant(asked.p, of, target)}>
          {t('agents.needs.grant', { role: of })}
        </Button>
      );
    }
    const provider = what === 'add_provider' || what === 'provider_key' || what === 'provider_roles';
    const [to, text]: readonly [Route, string] = provider
      ? [{ view: 'admin-providers' }, what === 'add_provider' ? t('providers.add') : t('agents.needs.open', { name: of })]
      : what === 'add_target'
        ? [{ view: 'admin-new', from: null }, t('admin.add')]
        : [{ view: 'admin-target', name: target }, t('agents.needs.open', { name: target })];
    return (
      <a
        href={href(to)}
        class="ds-button secondary small"
        data-testid={`app-agents-needs-mend-${need.what}`}
        onClick={what === 'add_provider' ? askOnClick('provider') : provider ? (e: MouseEvent) => !e.ctrlKey && !e.metaKey && !e.shiftKey && changeNext(of) : undefined}
      >
        {text}
      </a>
    );
  };

  return (
    <FormDialog
      form={form}
      open={asked !== null}
      title={t('agents.needs.title', { name })}
      message={<p>{t('agents.needs.message')}</p>}
      onClose={onClose}
      onSubmit={() => check(typed)}
      submit={t('agents.needs.check')}
    >
      {form.field('target', t('agents.needs.target'), { first: true, required: true, list: 'app-agents-needs-targets' })}
      <datalist id="app-agents-needs-targets">
        {offered.map((target) => (
          <option key={target} value={target} />
        ))}
      </datalist>
      <div role="status" data-testid="app-agents-needs-answer">
        {answer !== null && (
          <>
            {answer.said.met && <p>{t('agents.needs.met', { name, target: answer.target })}</p>}
            <ul class="agents-needs">
              {answer.said.needs.map((need) => (
                <li key={need.what} data-testid={`app-agents-needs-line-${need.what}`}>
                  <StatusPill tone={need.mend === null ? 'success' : 'warning'}>{t(need.mend === null ? 'agents.needs.ok' : 'agents.needs.missing')}</StatusPill>
                  <span>{need.text}</span>
                  {mend(need, answer.target)}
                </li>
              ))}
            </ul>
          </>
        )}
      </div>
    </FormDialog>
  );
}
