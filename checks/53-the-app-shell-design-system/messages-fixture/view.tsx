// The messages lint's fixture. messages.sh expects the lint to report
// exactly the lines that expected.txt lists, and no other.
import { t } from './strings.ts';

export function View(props: { name: string; count: number }) {
  const label = t('home.search.label');
  return (
    <section class="panel wide" aria-label={label} data-testid="app-home">
      <h1>Targets</h1>
      <p>{t('home.count', { count: props.count })}</p>
      <button type="button" aria-label="Close">{t('session.close')}</button>
      <input title="Search" placeholder={t('home.search.placeholder')} />
      <p>{props.name}</p>
      <span>{' · '}</span>
      <p>{'Sign out now'}</p>
      <p>
        No targets match
      </p>
    </section>
  );
}
