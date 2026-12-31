<!-- Salsa beside Guacamole on the home page: the README's first side-by-side clip and the first
     rows of its table (bench.data.ts reads them), so the numbers are the last run's.

     <HomeBench :rows="6" />     shows nothing when the README has no measured section. -->
<script setup lang="ts">
import { computed } from 'vue';

import { data } from './bench.data.ts';
import Clip from './Clip.vue';

const props = withDefaults(defineProps<{ rows?: number; clip?: number }>(), { rows: 6, clip: 0 });

const clip = computed(() => data.clips[props.clip] ?? data.clips[0]);
const shown = computed(() => data.rows.slice(0, props.rows));
</script>

<template>
  <div v-if="shown.length > 0" class="salsa-bench">
    <Clip v-if="clip" :webm="clip.webm" :webp="clip.webp" :alt="`${clip.title}: Salsa on the left, Guacamole on the right`" :width="1280" :height="512">
      {{ clip.title }}. Salsa is on the left and Guacamole on the right, recorded one after the other on the same shaped link and
      shown at true speed.
    </Clip>
    <div class="salsa-bench-table" tabindex="0" role="region" aria-label="Salsa and Guacamole, measured">
      <table>
        <thead>
          <tr>
            <th scope="col"><span class="visually-hidden">What was measured</span></th>
            <th scope="col">Salsa</th>
            <th scope="col">Guacamole 1.6</th>
            <th scope="col"><span class="visually-hidden">The difference</span></th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="row in shown" :key="row.what">
            <th scope="row">{{ row.what }}</th>
            <td class="salsa-bench-salsa" data-label="Salsa">{{ row.salsa }}</td>
            <td data-label="Guacamole">{{ row.guacamole }}</td>
            <td class="salsa-bench-factor">{{ row.factor }}</td>
          </tr>
        </tbody>
      </table>
    </div>
    <p class="salsa-bench-note">
      Each number is the median of one run<template v-if="data.run"> ({{ data.run }})</template
      ><template v-if="data.tally">: {{ data.tally }}</template>
      <slot />
    </p>
  </div>
</template>
