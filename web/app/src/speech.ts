// Speech to text in the app: the microphones' words, and a clip's
// words from Salsa (`speech_transcribe`). The microphone itself is @salsa/client's (`microphone`),
// which New task and home's task box load at its first press (runs/microphone.tsx), and the agent
// panel's `<salsa-agent>` carries.

import type { MicrophoneWords } from '@salsa/client';

import { api, isCode, messageOf } from './api.ts';
import { t } from './messages/index.ts';

export function speechWords(): MicrophoneWords {
  return { speak: t('speech.speak'), stop: t('speech.stop'), denied: t('speech.denied'), silent: t('speech.silent') };
}

/** A clip's words; or a rejection whose message says why there are none: the provider's trouble,
 * a clip over the limits or speech turned off meanwhile (the server's words), or the app's. */
export function transcribe(clip: Blob): Promise<string> {
  return api.speechTranscribe(clip).then(
    ({ text, trouble }) => {
      if (text === null) throw new Error(trouble ?? t('speech.silent'));
      return text;
    },
    (e: unknown) => {
      throw new Error(isCode(e, 403) || isCode(e, 413) || isCode(e, 429) ? e.detail : messageOf(e));
    },
  );
}
