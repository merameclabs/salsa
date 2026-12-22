// The hook that names the props the app's build wrote short in full again (short-props.ts), set as
// this module is run: main.tsx imports it first, so it is set before any module makes an element.

import { options } from 'preact';

import { namesInFull } from './short-props.ts';

namesInFull(options);
