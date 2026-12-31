<!-- A short clip of the product: a WebM that plays, muted and looping, while it is on screen.

     <Clip name="hero" alt="What the clip shows">An optional caption.</Clip>

     `name` is a clip of tools/clips (NAME.webm and NAME.webp on the docs-media branch). One that
     isn't 1920 by 1080 gives its size, as ffprobe prints it: `:width="1920" :height="1302"`.
     Any other clip is named by its files:

     <Clip webm="URL.webm" webp="URL.webp" poster="URL.png" :width="1280" :height="512" alt="…" />

     - `webm` is the clip. `webp` is the same clip as an animated picture, shown where the browser
       can't play the WebM. `poster` is a still, shown until the clip plays, and where neither
       loads. Each is an `https:` address, or a file beside the page (`./guides/images/x.png`).
     - With "reduce motion" asked for, nothing moves until the reader presses Play, and the
       animated picture is never shown.
     - `width` and `height` are the clip's size in pixels: the page keeps its place before it loads.
       Once the clip has loaded, its own size is the one used, so a wrong size is never a
       stretched or letterboxed picture, only a page that moves once.
     - With only `poster`, it is a still in the same frame. -->
<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue';

const props = defineProps<{
  name?: string;
  webm?: string;
  webp?: string;
  poster?: string;
  alt: string;
  width?: number;
  height?: number;
}>();

const MEDIA = 'https://github.com/merameclabs/salsa/raw/docs-media';
const webm = computed(() => props.webm ?? (props.name ? `${MEDIA}/${props.name}.webm` : undefined));
const webp = computed(() => props.webp ?? (props.name ? `${MEDIA}/${props.name}.webp` : undefined));
/** The clip's own size, once the browser has read it from the file. */
const learnt = ref<{ width: number; height: number } | null>(null);
const width = computed(() => learnt.value?.width ?? props.width ?? (props.name ? 1920 : undefined));
const height = computed(() => learnt.value?.height ?? props.height ?? (props.name ? 1080 : undefined));

const video = ref<HTMLVideoElement | null>(null);
/** The WebM can't be played here: the animated picture, or the still, stands in. */
const failed = ref(false);
/** The animated picture didn't load either: the still is what is left. */
const webpFailed = ref(false);
const playing = ref(false);
const reduced = ref(false);
/** The reader pressed Pause: scrolling the clip back onto the screen doesn't start it again. */
let held = false;
let observer: IntersectionObserver | null = null;
let motion: MediaQueryList | null = null;

function play(): void {
  const v = video.value;
  if (v === null) return;
  // A browser that refuses (its own autoplay rule) leaves the poster and the Play button; one
  // that can't play the file at all gets the animated picture.
  v.play().catch((e: unknown) => {
    if (e instanceof DOMException && e.name === 'NotSupportedError') failed.value = true;
  });
}

function toggle(): void {
  const v = video.value;
  if (v === null) return;
  if (v.paused) {
    held = false;
    play();
  } else {
    held = true;
    v.pause();
  }
}

function learn(): void {
  const v = video.value;
  if (v !== null && v.videoWidth > 0 && v.videoHeight > 0) learnt.value = { width: v.videoWidth, height: v.videoHeight };
}

function onMotion(): void {
  reduced.value = motion?.matches ?? false;
  if (reduced.value) video.value?.pause();
}

onMounted(() => {
  motion = window.matchMedia('(prefers-reduced-motion: reduce)');
  reduced.value = motion.matches;
  motion.addEventListener('change', onMotion);
  const v = video.value;
  if (v === null) return;
  learn();
  // The page's HTML came before this script: a file that failed to load has already said so.
  if (v.canPlayType('video/webm') === '' || v.networkState === HTMLMediaElement.NETWORK_NO_SOURCE) {
    failed.value = true;
    return;
  }
  observer = new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) v.pause();
        else if (!reduced.value && !held) play();
      }
    },
    { threshold: 0.35 },
  );
  observer.observe(v);
});

onBeforeUnmount(() => {
  observer?.disconnect();
  motion?.removeEventListener('change', onMotion);
});
</script>

<template>
  <!-- Neither the clip nor its picture loaded, and there is no still: nothing is better than an empty frame. -->
  <figure v-if="!(failed && webpFailed && !poster)" class="salsa-clip">
    <div class="salsa-clip-frame">
      <template v-if="webm && !failed">
        <video
          ref="video"
          muted
          loop
          playsinline
          :preload="poster ? 'none' : 'metadata'"
          :poster="poster"
          :width="width"
          :height="height"
          :aria-label="alt"
          @loadedmetadata="learn"
          @play="playing = true"
          @pause="playing = false"
        >
          <source :src="webm" type="video/webm" @error="failed = true" />
        </video>
        <button type="button" class="salsa-clip-toggle" :aria-label="playing ? 'Pause the clip' : 'Play the clip'" @click="toggle">
          <svg v-if="playing" viewBox="0 0 24 24" aria-hidden="true"><path d="M8 5v14M16 5v14" /></svg>
          <svg v-else viewBox="0 0 24 24" aria-hidden="true"><path d="M7 4.5v15l12-7.5z" /></svg>
          <span>{{ playing ? 'Pause' : 'Play' }}</span>
        </button>
      </template>
      <img
        v-else-if="webm && webp && !reduced && !webpFailed"
        :src="webp"
        :alt="alt"
        :width="width"
        :height="height"
        loading="lazy"
        @error="webpFailed = true"
      />
      <img v-else-if="poster" :src="poster" :alt="alt" loading="lazy" />
      <a v-if="webm && failed && (reduced || !webp || webpFailed)" class="salsa-clip-toggle" :href="webm">Open the clip</a>
    </div>
    <figcaption v-if="$slots.default"><slot /></figcaption>
  </figure>
</template>
