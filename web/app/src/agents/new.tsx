// A new service principal (Agents' access): its name, its roles, and the CA file its agent file names
// when the server's certificate isn't from a public CA. "Make the key and add it" makes a P-256
// key in the browser (WebCrypto), sends only its public JWK (`admin_principal_put`, `If-None-Match:
// *`), then offers the key (PKCS#8 PEM) and the agent file to save, with the `chmod 600` salsa
// needs and the command the agent runs. The key lives in this view's state alone: Done, or leaving
// the view, forgets it.

import type { AdminPrincipal } from '@salsa/api';
import { useContext, useEffect, useRef, useState } from 'preact/hooks';

import { type MadeKey, agentFile, fileNames, makeKey, roleInvalid, rolesOf, serverUrl } from '../agents.ts';
import { api, fieldErrors, isCode, refusalOf, signedOut } from '../api.ts';
import { setFlash } from '../admin/common.ts';
import { saveAs } from '../download.ts';
import { Button } from '../ds/button.tsx';
import { Field } from '../ds/field.tsx';
import { Form, type FormError } from '../ds/form.tsx';
import { t } from '../messages/index.ts';
import { go } from '../navigate.ts';
import { href } from '../routes.ts';
import { User } from '../views/user.ts';
import { AgentsNav } from './nav.tsx';

/** The form's fields, by where an error is: their DOM ids and labels. */
const PLACES = {
  name: { id: 'app-agents-new-name', label: () => t('agents.new.name') },
  roles: { id: 'app-agents-new-roles', label: () => t('agents.new.roles') },
} as const;

/** A principal just made, and its files, until Done. */
interface Made {
  readonly principal: AdminPrincipal;
  readonly key: MadeKey;
  readonly agent: string;
}

export function NewPrincipal() {
  const { signedOut: onSignedOut } = useContext(User);
  const [name, setName] = useState('');
  const [roles, setRoles] = useState('');
  const [ca, setCa] = useState('');
  const [busy, setBusy] = useState(false);
  const [errors, setErrors] = useState<{ readonly list: readonly FormError[]; readonly seq: number; readonly at: ReadonlyMap<string, string> }>({
    list: [],
    seq: 0,
    at: new Map(),
  });
  const [made, setMade] = useState<Made | null>(null);
  const [said, setSaid] = useState('');
  const filesHeading = useRef<HTMLHeadingElement>(null);

  // The files' step takes the focus, so that a keyboard or screen-reader user finds it.
  useEffect(() => {
    if (made !== null) filesHeading.current?.focus();
  }, [made]);

  const fail = (list: FormError[], at: Map<string, string>) => setErrors((old) => ({ list, seq: old.seq + 1, at }));
  const failAt = (where: 'name' | 'roles', detail: string) =>
    fail([{ field: PLACES[where].id, text: t('admin.form.error', { label: PLACES[where].label(), detail }) }], new Map([[where, detail]]));

  const add = async () => {
    const wanted = name.trim();
    if (wanted === '') {
      failAt('name', t('agents.new.name-required'));
      return;
    }
    setBusy(true);
    let key: MadeKey;
    try {
      key = await makeKey();
    } catch {
      setBusy(false);
      fail([{ field: null, text: t('agents.new.key-failed') }], new Map());
      return;
    }
    try {
      const principal = await api.adminPrincipalPut(wanted, { jwk: key.jwk, roles: rolesOf(roles) }, { ifNoneMatch: '*' });
      setBusy(false);
      setMade({ principal, key, agent: agentFile(serverUrl(location), principal.name, ca) });
    } catch (e: unknown) {
      setBusy(false);
      if (signedOut(e)) {
        onSignedOut();
        return;
      }
      if (isCode(e, 412, 'exists')) {
        failAt('name', t('agents.new.exists', { name: wanted }));
        return;
      }
      const at = new Map<string, string>();
      const list: FormError[] = [];
      for (const error of fieldErrors(e)) {
        const where = error.in === 'path' ? 'name' : error.name.startsWith('/roles') ? 'roles' : error.name.startsWith('/jwk') ? 'jwk' : null;
        if (where === null) {
          list.push({ field: null, text: error.detail });
          continue;
        }
        // The name's and a role's rules in words, not the server's pattern.
        const detail = where === 'name' ? t('agents.new.name-invalid') : roleInvalid(error.name) ? t('agents.role-invalid') : error.detail;
        if (where !== 'jwk' && !at.has(where)) at.set(where, detail);
        list.push({ field: where === 'jwk' ? null : PLACES[where].id, text: where === 'jwk' ? detail : t('admin.form.error', { label: PLACES[where].label(), detail }) });
      }
      // A sysadmin's agent with a role that makes a kind of admin: the server's words, which name it.
      if (list.length === 0) list.push({ field: null, text: refusalOf(e) });
      fail(list, at);
    }
  };

  const done = () => {
    if (made !== null) setFlash(t('agents.added', { name: made.principal.name }));
    setMade(null);
    go(href({ view: 'admin-agents' }));
  };

  if (made !== null) {
    const files = fileNames(made.principal.name);
    return (
      <>
        <AgentsNav current="principals" />
        <section class="agents-files" aria-labelledby="app-agents-files-heading" data-testid="app-agents-files">
          <h2 id="app-agents-files-heading" tabIndex={-1} ref={filesHeading}>
            {t('agents.files.title', { name: made.principal.name })}
          </h2>
          <p>{t('agents.files.text')}</p>
          <div class="agents-buttons">
            <Button
              variant="primary"
              testId="app-agents-files-key"
              onClick={() => {
                saveAs(new Blob([made.key.pem], { type: 'application/x-pem-file' }), files.key);
                setSaid(t('agents.files.saved', { file: files.key }));
              }}
            >
              {t('agents.files.key')}
            </Button>
            <Button
              variant="primary"
              testId="app-agents-files-agent"
              onClick={() => {
                saveAs(new Blob([made.agent], { type: 'application/json' }), files.agent);
                setSaid(t('agents.files.saved', { file: files.agent }));
              }}
            >
              {t('agents.files.agent')}
            </Button>
          </div>
          <p role="status" data-testid="app-agents-files-said">
            {said}
          </p>
          <p class="agents-command" data-testid="app-agents-files-chmod">
            {t('agents.files.chmod', { file: files.key })}
          </p>
          <p class="agents-command" data-testid="app-agents-files-use">
            {t('agents.files.use', { file: files.agent })}
          </p>
          <p>
            <Button testId="app-agents-files-done" onClick={done}>
              {t('agents.files.done')}
            </Button>
          </p>
        </section>
      </>
    );
  }

  return (
    <>
      <AgentsNav current="principals" />
      <Form
        id="app-agents-new-form"
        errors={errors.list}
        errorsSeq={errors.seq}
        onSubmit={() => void add()}
        submit={t('agents.new.save')}
        busy={busy}
        submitTestId="app-agents-new-save"
        summaryTestId="app-agents-new-errors"
        actions={
          <a href={href({ view: 'admin-agents' })} class="ds-button" data-testid="app-agents-new-cancel">
            {t('agents.new.cancel')}
          </a>
        }
      >
        <Field
          id="app-agents-new-name"
          label={t('agents.new.name')}
          description={t('agents.new.name.help')}
          value={name}
          onInput={setName}
          required
          error={errors.at.get('name')}
        />
        <Field
          id="app-agents-new-roles"
          label={t('agents.new.roles')}
          description={t('agents.new.roles.help')}
          value={roles}
          onInput={setRoles}
          error={errors.at.get('roles')}
        />
        <Field id="app-agents-new-ca" label={t('agents.new.ca')} description={t('agents.new.ca.help')} value={ca} onInput={setCa} />
      </Form>
    </>
  );
}
