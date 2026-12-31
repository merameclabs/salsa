// The admin's views: one chunk, which the
// shell imports lazily, so the entry carries neither the form nor TargetSettingsSchema, nor the
// people's views (Users, a user, Roles), nor agents' access's views (the agents with a key, a new
// one, the policy, the apps, every person's connector tokens, the settings, and the model
// providers), nor Enrolment keys, Nodes and Operations. The oversight's views (an auditor's too) and the design system's gallery are in it as
// well: as chunks of their own they cost app_js_kb 1.5 kB more.

import { ClientsView } from '../agents/clients.tsx';
import { NewPrincipal } from '../agents/new.tsx';
import { PolicyView } from '../agents/policy.tsx';
import { Principals } from '../agents/principals.tsx';
import { ProvidersView } from '../agents/providers.tsx';
import { SettingsView } from '../agents/settings.tsx';
import { TokensView } from '../agents/tokens.tsx';
import type { AdminRoute } from '../routes.ts';
import { Connections } from './connections.tsx';
import { Editor } from './editor.tsx';
import { KeysView } from './keys.tsx';
import { NodesView } from './nodes.tsx';
import { OperationsView } from './operations.tsx';
import { Roles } from './roles.tsx';
import { UserPage } from './user.tsx';
import { Users } from './users.tsx';

export function AdminView({ route }: { readonly route: AdminRoute }) {
  switch (route.view) {
    case 'admin-targets':
      return <Connections q={route.q} folder={route.folder ?? ''} />;
    case 'admin-new':
      return <Editor mode={{ kind: 'new', from: route.from }} key={`new ${route.from ?? ''}`} />;
    case 'admin-target':
      return <Editor mode={{ kind: 'edit', name: route.name }} key={`edit ${route.name}`} />;
    case 'admin-keys':
      return <KeysView />;
    case 'admin-users':
      return <Users q={route.q} />;
    case 'admin-user':
      return <UserPage id={route.id} key={route.id} />;
    case 'admin-roles':
      return <Roles />;
    case 'admin-agents':
      return <Principals />;
    case 'admin-agent-new':
      return <NewPrincipal />;
    case 'admin-policy':
      return <PolicyView />;
    case 'admin-clients':
      return <ClientsView />;
    case 'admin-providers':
      return <ProvidersView />;
    case 'admin-tokens':
      return <TokensView />;
    case 'admin-settings':
      return <SettingsView />;
    case 'admin-nodes':
      return <NodesView />;
    case 'admin-operations':
      return <OperationsView />;
  }
}

export { OversightView } from '../oversight/views.tsx';
export { GalleryView } from '../views/gallery.tsx';
