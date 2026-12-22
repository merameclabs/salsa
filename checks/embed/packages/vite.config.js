// The host's build (checks/embed/packages.sh runs it with the repository's Vite): the plain
// example's two pages, their scripts bundled with the packages they import by name. It imports
// nothing itself: the project has only Salsa's two packages installed.
export default {
  build: {
    target: 'es2024',
    assetsInlineLimit: 0,
    modulePreload: false,
    rollupOptions: { input: ['index.html', 'elements.html'] },
  },
};
