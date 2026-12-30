// A new service principal (Agents' access): its name, its roles, and the CA file its agent file names
// when the server's certificate isn't from a public CA. "Make the key and add it" makes a P-256
// key in the browser (WebCrypto), sends only its public JWK (`admin_principal_put`, `If-None-Match:
// *`), then offers the key (PKCS#8 PEM) and the agent file to save, with the `chmod 600` salsa
// needs and the command the agent runs. The key lives in this view's state alone: Done, or leaving
// the view, forgets it.

import type { AdminPrincipal } from '@salsa/api';
import { useEffect, useRef, useState } from 'preact/hooks';

import { type MadeKey, agentFile, fileNames, makeKey, roleInvalid, rolesOf, serverUrl } from '../agents.ts';
import { api, isCode } from '../api.ts';
import { setFlash } from '../admin/common.ts';
import { useForm } from '../admin/form.tsx';
import { saveAs } from '../download.ts';
import { Button } from '../ds/button.tsx';
import { Form } from '../ds/form.tsx';
import { t } from '../messages/index.ts';
import { go } from '../navigate.ts';
import { href } from '../routes.ts';
import { AgentsNav } from './nav.tsx';

/** A principal just made, and its files, until Done. */
interface Made {
  readonly principal: AdminPrincipal;
  readonly key: MadeKey;
  readonly agent: string;
}

export function NewPrincipal() {
  const form = useForm('app-agents-new', { name: '', roles: '', ca: '' });
  const [made, setMade] = useState<Made | null>(null);
  const [said, setSaid] = useState('');
  const filesHeading = useRef<HTMLHeadingElement>(null);

  // The files' step takes the focus, so that a keyboard or screen-reader user finds it.
  useEffect(() => {
    if (made !== null) filesHeading.current?.focus();
  }, [made]);

  const add = async () => {
    const { roles, ca } = form.values;
    const name = form.values.name.trim();
    if (name === '') return form.fail(['name', t('agents.new.name-required')]);
    form.setBusy(true);
    let key: MadeKey;
    try {
      key = await makeKey();
    } catch {
      return form.fail([null, t('agents.new.key-failed')]);
    }
    try {
      const principal = await api.adminPrincipalPut(name, { jwk: key.jwk, roles: rolesOf(roles) }, { ifNoneMatch: '*' });
      form.setBusy(false);
      setMade({ principal, key, agent: agentFile(serverUrl(location), principal.name, ca) });
    } catch (e: unknown) {
      if (isCode(e, 412, 'exists')) return form.fail(['name', t('agents.new.exists', { name })]);
      // The name's and a role's rules in words, not the server's pattern.
      form.refused(e, (error) => (error.in === 'path' ? ['name', t('agents.new.name-invalid')] : roleInvalid(error.name) ? ['roles', t('agents.role-invalid')] : undefined));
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
          <p class="agents-command" data-testid="app-agents-files-mcp">
            {t('agents.files.mcp', { file: files.agent })}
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
        errors={form.summary()}
        errorsSeq={form.seq}
        onSubmit={() => void add()}
        submit={t('agents.new.save')}
        busy={form.busy}
        submitTestId="app-agents-new-save"
        summaryTestId="app-agents-new-errors"
        actions={
          <a href={href({ view: 'admin-agents' })} class="ds-button" data-testid="app-agents-new-cancel">
            {t('agents.new.cancel')}
          </a>
        }
      >
        {form.field('name', t('agents.new.name'), { description: t('agents.new.name.help'), required: true })}
        {form.field('roles', t('agents.new.roles'), { description: t('agents.new.roles.help') })}
        {form.field('ca', t('agents.new.ca'), { description: t('agents.new.ca.help') })}
      </Form>
    </>
  );
}
