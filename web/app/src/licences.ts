// Where the server serves Salsa's licence and its notices of the works of others, as text
// (`GET /licences/NAME`, for anyone): the files that go with every copy of the server and of the
// client it offers. The user's menu opens the last; a client's download names all three.

/** Each file's name and its address, in the order they are read. */
export const LICENCE_FILES = [
  ['LICENSE', '/licences/LICENSE'],
  ['NOTICE', '/licences/NOTICE'],
  ['THIRD-PARTY-NOTICES', '/licences/THIRD-PARTY-NOTICES'],
] as const;

/** The copyright notices and licence texts of every work Salsa's programs are built from. */
export const THIRD_PARTY_NOTICES = LICENCE_FILES[2][1];
