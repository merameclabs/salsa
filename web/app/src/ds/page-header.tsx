// The page header: a page's title (its <h1>, which takes the focus on
// navigation, as `Page`'s does), one line that says what the page is for, and the page's main
// action at its end. `as` makes the title another heading, where the page already has its <h1> (the
// gallery's sample). The gallery alone draws this one: a view's header is `Page`'s
// (views/states.tsx), which writes the same classes round its own <h1>.

import type { ComponentChildren } from 'preact';

export interface PageHeaderProps {
  readonly title: string;
  readonly as?: 'h1' | 'h3';
  /** One line under the title. */
  readonly text?: string;
  /** The page's main action: one primary button or link. */
  readonly action?: ComponentChildren;
  readonly testId?: string;
}

export function PageHeader({ title, as: Heading = 'h1', text, action, testId }: PageHeaderProps) {
  return (
    <header class="ds-page-header" data-testid={testId}>
      <div class="ds-page-header-words">
        <Heading class="ds-page-title" tabIndex={Heading === 'h1' ? -1 : undefined}>
          {title}
        </Heading>
        {text !== undefined && <p>{text}</p>}
      </div>
      {action !== undefined && <div>{action}</div>}
    </header>
  );
}
