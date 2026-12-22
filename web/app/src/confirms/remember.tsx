// Remember this field: on a confirmed `type_secret`'s
// own page, an admin names the field the person confirmed and registers it as a field template of
// its target (admin_field_template_put with `If-None-Match: *`), which a policy may then let the
// agent's `type_secret` go into without a person. The server makes it from the confirmation it
// keeps: nothing but the confirmation's id and the name is sent.
//
// - Shown to an admin only, for a `secret.type` confirmed or used, with its screen.
// - The server's refusals are said at the name: a name in use on the target, a name it refuses,
//   a confirmation it no longer keeps. Once registered, the form gives way to what was done, and
//   the link to the target's page (which has the focus), where its templates are listed and
//   removed.

import type { Approval } from '@salsa/api';
import { useContext, useEffect, useRef, useState } from 'preact/hooks';

import { api, fieldErrors, isCode, messageOf, signedOut } from '../api.ts';
import { Field } from '../ds/field.tsx';
import { Form, type FormError } from '../ds/form.tsx';
import { t } from '../messages/index.ts';
import { href } from '../routes.ts';
import { User } from '../views/user.ts';

const NAME = 'app-confirm-template-name';

export function RememberField({ approval: a }: { readonly approval: Approval }) {
  const { signedOut: onSignedOut } = useContext(User);
  const [name, setName] = useState('');
  const [busy, setBusy] = useState(false);
  const [errors, setErrors] = useState<{ readonly list: readonly FormError[]; readonly at?: string; readonly seq: number }>({ list: [], seq: 0 });
  const [done, setDone] = useState<string | null>(null);
  // Once registered, the form's button is gone: the focus goes to the target's page's link.
  const link = useRef<HTMLAnchorElement>(null);
  useEffect(() => {
    if (done !== null) link.current?.focus();
  }, [done]);

  const fail = (detail: string) =>
    setErrors((old) => ({ list: [{ field: NAME, text: t('confirm.template.error', { detail }) }], at: detail, seq: old.seq + 1 }));

  const remember = () => {
    const wanted = name.trim();
    if (wanted === '') {
      fail(t('confirm.template.required'));
      return;
    }
    setBusy(true);
    api.adminFieldTemplatePut(a.target, wanted, { approval: a.id }, { ifNoneMatch: '*' }).then(
      (template) => {
        setBusy(false);
        setDone(template.name);
      },
      (e: unknown) => {
        setBusy(false);
        if (signedOut(e)) onSignedOut();
        else if (isCode(e, 412)) fail(t('confirm.template.exists', { name: wanted, target: a.target }));
        else fail(fieldErrors(e)[0]?.detail ?? messageOf(e));
      },
    );
  };

  return (
    <section class="admin-section confirm-remember" aria-labelledby="app-confirm-template-title" data-testid="app-confirm-template">
      <div class="admin-section-head">
        <h2 id="app-confirm-template-title">{t('confirm.template.title')}</h2>
        <p>{t('confirm.template.text', { target: a.target })}</p>
      </div>
      <p role="status" data-testid="app-confirm-template-done">
        {done === null ? '' : t('confirm.template.done', { name: done, target: a.target })}
      </p>
      {done !== null ? (
        <p>
          <a ref={link} href={href({ view: 'admin-target', name: a.target })} data-testid="app-confirm-template-target">
            {t('confirm.template.see', { target: a.target })}
          </a>
        </p>
      ) : (
        <Form
          id="app-confirm-template-form"
          errors={errors.list}
          errorsSeq={errors.seq}
          onSubmit={remember}
          submit={t('confirm.template.submit')}
          busy={busy}
          submitTestId="app-confirm-template-submit"
          summaryTestId="app-confirm-template-errors"
        >
          <Field
            id={NAME}
            label={t('confirm.template.name')}
            description={t('confirm.template.name.text')}
            value={name}
            onInput={(value) => {
              setName(value);
              setErrors((old) => ({ list: [], seq: old.seq }));
            }}
            error={errors.at}
            required
          />
        </Form>
      )}
    </section>
  );
}
