// A view's heading set by what it loads (a user's page is headed by their name, else their
// email, else their id): the shell's page gives its view a setter, so the heading stays one element
// and keeps the focus it took on navigation.

import { createContext } from 'preact';

export const Heading = createContext<(text: string | null) => void>(() => {});
