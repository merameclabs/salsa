// Preferences' chats: Microsoft Teams, Slack and Discord,
// each a section of its own: whether the person's account there is linked, so that Salsa tells them
// there what their runs need (the kinds `notify` chooses, above) and they confirm held actions
// there. Linking is a code (`chat_link_code`) the person sends to Salsa's bot from the chat (the
// API's `command`: `link CODE`, or Discord's `/link CODE`): the section reads the link again every
// few seconds while a code waits, and says when it is linked. Unlink removes it by its tag. Each is
// shown only on a server with that chat's bot.

import type { ChatLink } from '@salsa/api';
import { useContext, useEffect, useRef, useState } from 'preact/hooks';

import { api, messageOf, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { type MessageKey, t } from '../messages/index.ts';
import { when } from '../when.ts';
import { User } from './user.ts';

/** How often the link is read again while a code waits, in milliseconds. */
const POLL_MS = 3000;

/** The chats, in the order Preferences shows them. */
export const CHATS = ['teams', 'slack', 'discord'] as const;
export type Chat = (typeof CHATS)[number];

/** Each chat's name for a person (a product's name, the same in each language), and the first
 * part of its section's test ids. */
const NAMES = { teams: 'chat.name.teams', slack: 'chat.name.slack', discord: 'chat.name.discord' } as const satisfies Record<Chat, MessageKey>;
const IDS: Record<Chat, string> = { teams: 'app-teams', slack: 'app-slack', discord: 'app-discord' };

export function ChatSection({ chat }: { chat: Chat }) {
  const name = t(NAMES[chat]);
  const id = IDS[chat];
  const { signedOut: onSignedOut } = useContext(User);
  const [link, setLink] = useState<ChatLink | null>(null);
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState('');
  const [error, setError] = useState<string | null>(null);
  const linkButton = useRef<HTMLButtonElement>(null);
  const unlinkButton = useRef<HTMLButtonElement>(null);
  // The button that takes the focus once the section changes under it: the one that replaced the
  // button that had it.
  const refocus = useRef<'link' | 'unlink' | null>(null);

  const failed = (e: unknown) => {
    setBusy(false);
    if (signedOut(e)) onSignedOut();
    else setError(messageOf(e));
  };
  const read = () => api.chatLinkGet(chat);

  useEffect(() => {
    let live = true;
    read().then(
      (l) => live && setLink(l),
      (e: unknown) => live && failed(e),
    );
    return () => {
      live = false;
    };
  }, []);

  // While a code waits for the bot, the link is read again, until it is linked or the code ends.
  const waiting = link !== null && link.linked === null && link.code !== null;
  useEffect(() => {
    if (!waiting) return undefined;
    const timer = window.setInterval(() => {
      read().then((l) => {
        if (l.linked !== null) {
          if (document.activeElement === linkButton.current) refocus.current = 'unlink';
          setStatus(t('chat.linked', { chat: name }));
        }
        setLink(l);
      }, failed);
    }, POLL_MS);
    return () => window.clearInterval(timer);
  }, [waiting]);

  useEffect(() => {
    const target = refocus.current === 'link' ? linkButton.current : refocus.current === 'unlink' ? unlinkButton.current : null;
    if (target !== null) {
      target.focus();
      refocus.current = null;
    }
  }, [link]);

  if (link === null || !link.bot) {
    return error === null ? null : (
      <p role="alert" class="state-error" data-testid={`${id}-error`}>
        {error}
      </p>
    );
  }

  const code = () => {
    setBusy(true);
    setStatus('');
    setError(null);
    api
      .chatLinkCode(chat)
      .then(() => read())
      .then((l) => {
        setBusy(false);
        setLink(l);
      }, failed);
  };

  const unlink = () => {
    setBusy(true);
    setStatus('');
    setError(null);
    api
      .chatLinkDelete(chat, { ifMatch: link.etag })
      .then(() => read())
      .then((l) => {
        setBusy(false);
        refocus.current = 'link';
        setStatus(t('chat.unlinked', { chat: name }));
        setLink(l);
      }, failed);
  };

  return (
    <section class="prefs-passkeys" data-testid={`app-prefs-${chat}`} aria-labelledby={`app-prefs-${chat}-title`}>
      <h2 id={`app-prefs-${chat}-title`}>{name}</h2>
      {link.linked !== null ? (
        <>
          <p class="view-text" data-testid={`${id}-standing`}>
            {t('chat.standing.linked', { name: link.linked.name, chat: name, when: when(link.linked.linked_at) })}
          </p>
          <p>
            <Button testId={`${id}-unlink`} busy={busy} onClick={unlink} buttonRef={unlinkButton}>
              {t('chat.unlink', { chat: name })}
            </Button>
          </p>
        </>
      ) : (
        <>
          <p class="view-text" data-testid={`${id}-standing`}>
            {t('chat.standing.unlinked', { chat: name })}
          </p>
          {link.code !== null && link.command !== null && (
            <p class="view-text" data-testid={`${id}-code`}>
              {t(chat === 'discord' ? 'chat.code.command' : 'chat.code', { chat: name, when: when(link.code.expires_at) })}{' '}
              <code data-testid={`${id}-command`}>{link.command}</code>
            </p>
          )}
          <p>
            <Button testId={`${id}-link`} busy={busy} onClick={code} buttonRef={linkButton}>
              {link.code === null ? t('chat.link', { chat: name }) : t('chat.link-again')}
            </Button>
          </p>
        </>
      )}
      <p role="status" data-testid={`${id}-status`} class="admin-status">
        {status}
      </p>
      {error !== null && (
        <p role="alert" class="state-error" data-testid={`${id}-error`}>
          {error}
        </p>
      )}
    </section>
  );
}
