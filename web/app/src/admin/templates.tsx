// Field templates: on a desktop target's page, the fields
// its agents' `type_secret` may type into without a person where the policy allows it
// (admin_field_template_list): each with its name, its field and screen, the confirmation it was
// made from and when, and Remove, which asks first (admin_field_template_delete with its tag).
//
// - One is made on a confirmed `type_secret`'s own page (confirms/remember.tsx): with none, the
//   panel says so.
// - A template removed elsewhere meanwhile is gone all the same; one replaced since (412) is said
//   in the dialog, and the list is read again.

import type { FieldTemplate } from '@salsa/api';
import { useContext, useEffect, useState } from 'preact/hooks';

import { api, isCode, messageOf, notFound, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { ConfirmDialog } from '../ds/dialog.tsx';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { User } from '../views/user.ts';
import { when } from '../when.ts';

type Listed =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'ready'; readonly items: readonly FieldTemplate[] };

/** The field templates of the stored desktop target `target`. */
export function FieldTemplates({ target }: { readonly target: string }) {
  const { signedOut: onSignedOut } = useContext(User);
  const [listed, setListed] = useState<Listed>({ state: 'loading' });
  const [removing, setRemoving] = useState<FieldTemplate | null>(null);
  const [status, setStatus] = useState('');

  const load = () => {
    api.adminFieldTemplateList(target).then(
      (answer) => setListed({ state: 'ready', items: answer.items }),
      (e: unknown) => {
        if (signedOut(e)) onSignedOut();
        else setListed({ state: 'error', message: messageOf(e) });
      },
    );
  };
  useEffect(load, [target]);

  const removed = (name: string, gone: boolean) => {
    setRemoving(null);
    setStatus(t(gone ? 'admin.templates.gone' : 'admin.templates.removed', { name }));
    load();
  };

  return (
    <section class="admin-section" aria-labelledby="admin-templates-title" data-testid="admin-templates">
      <div class="admin-section-head">
        <h2 id="admin-templates-title">{t('admin.templates.title')}</h2>
        <p>{t('admin.templates.text')}</p>
      </div>
      <p role="status" class="admin-status" data-testid="admin-templates-status">
        {status}
      </p>
      {listed.state === 'loading' && <Loading />}
      {listed.state === 'error' && <ErrorState message={listed.message} onRetry={load} />}
      {listed.state === 'ready' && listed.items.length === 0 && (
        <p class="admin-note" data-testid="admin-templates-none">
          {t('admin.templates.none')}
        </p>
      )}
      {listed.state === 'ready' && listed.items.length > 0 && (
        <Table
          id="admin-templates-table"
          wraps
          caption={t('admin.templates.caption', { target })}
          columns={[t('admin.table.name'), t('admin.templates.field'), t('admin.templates.screen'), t('admin.templates.from'), t('admin.templates.when')]}
          actions={t('admin.table.actions')}
          rows={listed.items.map((template) => ({
            key: template.name,
            header: <span data-testid={`admin-template-${template.name}`}>{template.name}</span>,
            cells: [
              t('admin.templates.field.value', { ...template.field }),
              t('admin.templates.screen.value', { ...template.screen }),
              template.approval,
              <time dateTime={template.created_at}>{when(template.created_at)}</time>,
            ],
            actions: (
              <Button
                variant="quiet"
                testId={`admin-template-remove-${template.name}`}
                label={t('admin.templates.remove.label', { name: template.name })}
                onClick={() => setRemoving(template)}
              >
                {t('admin.templates.remove')}
              </Button>
            ),
          }))}
        />
      )}
      <ConfirmDialog
        id="admin-template-remove"
        item={removing}
        title={(template) => t('admin.templates.remove.title', { name: template.name })}
        message={() => t('admin.templates.remove.message')}
        confirm={t('admin.templates.remove')}
        onCancel={() => setRemoving(null)}
        onConfirm={(template, fail) =>
          api.adminFieldTemplateDelete(target, template.name, { ifMatch: template.etag }).then(
            () => removed(template.name, false),
            (e: unknown) => {
              if (signedOut(e)) onSignedOut();
              else if (notFound(e)) removed(template.name, true);
              else {
                fail(isCode(e, 412) ? t('admin.templates.stale', { name: template.name }) : messageOf(e));
                if (isCode(e, 412)) load();
              }
            },
          )
        }
      />
    </section>
  );
}
