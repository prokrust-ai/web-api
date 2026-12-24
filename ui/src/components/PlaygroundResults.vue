<script setup lang="ts">
import { computed } from 'vue'
import { observationUtc, ranking, type Predictions } from '../playground'

const props = defineProps<{ result: Predictions; eventCount?: number }>()
const eventLabel = computed(() =>
  props.eventCount && props.eventCount > 1 ? 'With ' + props.eventCount + ' events' : 'With event',
)
const rows = computed(() => ranking(props.result))
const sides = computed(() =>
  props.result.withEvent
    ? [props.result.baseline, props.result.withEvent]
    : [props.result.baseline],
)
const score = new Intl.NumberFormat('en', { maximumSignificantDigits: 5 })
const change = new Intl.NumberFormat('en', {
  maximumSignificantDigits: 4,
  signDisplay: 'exceptZero',
})
function label({ type, value }: { type: string; value: string | number | boolean }) {
  if (type === 'Float64' && typeof value === 'string' && /^[\da-f]{16}$/i.test(value)) {
    const bits = new DataView(new ArrayBuffer(8))
    bits.setBigUint64(0, BigInt('0x' + value))
    return bits.getFloat64(0)
  }
  return value
}
</script>
<template>
  <section aria-label="Prediction results">
    <p role="status">
      <strong>{{ result.withEvent ? 'Comparison' : 'Baseline prediction' }}</strong>
      <span class="muted"
        >Entity {{ result.baseline.entityKey.value
        }}<template v-if="result.baseline.observationTimeNs">
          · {{ observationUtc(result.baseline.observationTimeNs) }}</template
        ></span
      >
    </p>
    <template v-if="rows">
      <table v-if="rows.length" aria-label="Ranked predictions">
        <thead>
          <tr>
            <th scope="col">
              {{ result.baseline.prediction.kind === 'links' ? 'Target ID' : 'Label' }}
            </th>
            <th scope="col">Baseline</th>
            <template v-if="result.withEvent"
              ><th scope="col">{{ eventLabel }}</th>
              <th scope="col">Change</th></template
            >
          </tr>
        </thead>
        <tbody>
          <tr v-for="(row, i) in rows" :key="i">
            <th scope="row">{{ label(row.target) }}</th>
            <td
              v-for="(item, index) in result.withEvent
                ? [row.baseline, row.withEvent]
                : [row.baseline]"
              :key="index"
            >
              <template v-if="item"
                >#{{ item.rank }}
                <span class="muted" :title="String(item.score)">{{
                  score.format(item.score)
                }}</span></template
              >
              <template v-else>—</template>
            </td>
            <td v-if="result.withEvent">
              <strong v-if="!row.baseline" class="gain">New</strong>
              <strong v-else-if="!row.withEvent" class="loss">Dropped</strong>
              <template v-else>
                <strong v-if="row.baseline.rank > row.withEvent.rank" class="gain"
                  >Up {{ row.baseline.rank - row.withEvent.rank }}</strong
                >
                <strong v-else-if="row.baseline.rank < row.withEvent.rank" class="loss"
                  >Down {{ row.withEvent.rank - row.baseline.rank }}</strong
                >
                <template v-else>Same rank</template>
                <span
                  :class="
                    row.withEvent.score > row.baseline.score
                      ? 'gain'
                      : row.withEvent.score < row.baseline.score
                        ? 'loss'
                        : 'muted'
                  "
                  >{{ change.format(row.withEvent.score - row.baseline.score) }}</span
                >
              </template>
            </td>
          </tr>
        </tbody>
      </table>
      <p v-else>No ranked matches returned.</p>
      <small v-if="rows.length" class="muted"
        >Rank and score<template v-if="result.withEvent">
          · Changes are relative to the baseline</template
        ></small
      >
    </template>
    <div v-else class="values">
      <div v-for="(side, i) in sides" :key="i">
        <strong>{{ i ? eventLabel : 'Baseline' }}</strong>
        <p v-if="side.prediction.kind === 'regression'">{{ side.prediction.value }}</p>
        <p v-else-if="side.prediction.kind === 'class'">
          Class {{ label(side.prediction.value.label) }}<br />
          Probabilities
          {{ side.prediction.value.probabilities.map((p) => score.format(p)).join(', ') }}
        </p>
        <ol v-else-if="side.prediction.kind === 'forecast'">
          <li v-for="(value, n) in side.prediction.value" :key="n">
            {{ value }}
            <span v-if="side.forecastWindows?.[n]" class="muted"
              >{{ observationUtc(side.forecastWindows[n].startNs) }} –
              {{ observationUtc(side.forecastWindows[n].endNs) }}</span
            >
          </li>
        </ol>
        <pre v-else>{{ side.prediction }}</pre>
      </div>
    </div>
  </section>
</template>
<style scoped>
section {
  font-variant-numeric: tabular-nums;
}
p {
  display: flex;
  flex-wrap: wrap;
  gap: 0.5rem;
  margin: 0.5rem 0;
  align-items: baseline;
}
p strong {
  font-size: 15px;
}
table {
  width: 100%;
  table-layout: fixed;
  border-spacing: 0;
  text-align: right;
  line-height: 1.5;
}
th,
td {
  padding: 0.55rem 0.8rem;
  border-bottom: 1px solid var(--color-border);
}
th:first-child {
  text-align: left;
}
thead {
  background: var(--color-background);
  color: var(--color-muted);
}
td span {
  display: inline-block;
  margin-left: 0.55rem;
}
.gain {
  color: var(--color-success);
}
.loss {
  color: var(--color-rust-text);
}
small {
  display: block;
  font-size: 12px;
  margin-top: 0.55rem;
}
.values {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 230px), 1fr));
  gap: 1rem;
}
.values > div {
  padding: 1rem;
  background: var(--color-background);
  border-radius: 6px;
}
@container (max-width: 550px) {
  th,
  td {
    padding: 0.5rem 0.2rem;
    font-size: 12px;
  }
  td span {
    display: block;
    margin: 0;
  }
}
</style>
