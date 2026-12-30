// The provider whose model writes a skill, in the two dialogs that have one written: Teach a skill's
// and the Skills page's. The first is chosen, as in a new task; with several, a list to change it.

import type { ProviderList } from '@salsa/api';
import type { VNode } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';

import { api, messageOf } from '../api.ts';
import { Select } from '../ds/select.tsx';
import { t } from '../messages/index.ts';

export interface Writer {
  /** The person has no provider; false until that is known. */
  readonly none: boolean;
  /** `skill_draft`'s, or nothing when there is none to name. */
  readonly body: { readonly provider?: string };
  /** The list, when there are several. */
  readonly select: VNode | null;
  readonly read: () => void;
}

/** The person's providers, read as the dialog opens for `shown` and again as the person comes back
 * to the tab (from setting one up, say); `failed` is told why they can't be read. */
export function useWriter(shown: unknown, id: string, failed: (why: string) => void): Writer {
  const [providers, setProviders] = useState<ProviderList['items'] | null>(null);
  const [provider, setProvider] = useState('');
  const asked = useRef(0);
  const read = () => {
    const seq = ++asked.current;
    api.providerList().then(
      ({ items }) => {
        if (seq !== asked.current) return;
        setProviders(items);
        setProvider((was) => (items.some((p) => p.name === was) ? was : (items[0]?.name ?? '')));
      },
      (e: unknown) => failed(messageOf(e)),
    );
  };
  useEffect(() => {
    if (shown === null) return;
    read();
    const seen = () => document.visibilityState === 'visible' && read();
    document.addEventListener('visibilitychange', seen);
    return () => document.removeEventListener('visibilitychange', seen);
  }, [shown]);
  return {
    none: providers?.length === 0,
    body: provider === '' ? {} : { provider },
    select:
      providers !== null && providers.length > 1 ? (
        <Select
          id={id}
          label={t('teach.provider')}
          value={provider}
          onChange={setProvider}
          choices={providers.map((p) => ({ value: p.name, label: `${p.name} (${p.model})` }))}
        />
      ) : null,
    read,
  };
}
