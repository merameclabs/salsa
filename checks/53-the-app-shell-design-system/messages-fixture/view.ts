// The messages lint's fixture, without JSX: see view.tsx.
import { t } from './strings.ts';

export function render(el: HTMLElement, name: string): void {
  el.textContent = 'Loading';
  el.title = t('home.title');
  el.setAttribute('data-testid', 'app-loading');
  el.dataset['kind'] = 'ssh';
  const msg = `Open ${name} now`;
  el.append(msg);
  console.warn('the element went away early');
  if (!el.isConnected) throw new Error('render needs a connected element');
  el.classList.add('state', 'state-loading');
  const key = 'Escape';
  el.ariaLabel = `${name}`;
  const pair = 'a b';
  const props = { title: 'Targets', 'data-testid': 'app-targets' };
  void [key, pair, props];
}
