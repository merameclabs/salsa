// ghostty-web, the terminal's emulator and renderer, as the sessions and Salsa's page use it
// through the client package (ghostty-web is @salsa/client's dependency
// alone). Its WebAssembly is fetched from the assets (assets.ts), never the data: URL ghostty-web
// would otherwise use.

export { FitAddon, type GhosttyCell, Terminal } from 'ghostty-web';
