// VitePress's default theme in the app's look (custom.css, from web/app/src/ds/tokens.css), with
// the two components the home page uses: a clip of the product, and the measured table.
import type { Theme } from 'vitepress';
import DefaultTheme from 'vitepress/theme';

import Clip from './Clip.vue';
import HomeBench from './HomeBench.vue';

import './custom.css';

const theme: Theme = {
  extends: DefaultTheme,
  enhanceApp({ app }) {
    app.component('Clip', Clip);
    app.component('HomeBench', HomeBench);
  },
};

export default theme;
