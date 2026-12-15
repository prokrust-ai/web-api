<script setup lang="ts">
import Button from 'primevue/button'
import InputText from 'primevue/inputtext'
import Select from 'primevue/select'
import {
  constraintMetrics,
  maxConstraints,
  newConstraint,
  type ConstraintInput,
} from '../study-constraints'

const rows = defineModel<ConstraintInput[]>({ required: true })
const modes = [
  { label: 'Absolute bounds', relative: false },
  { label: 'Personal frequency ratio', relative: true },
]
</script>

<template>
  <section class="field wide constraints" aria-label="Study constraints">
    <h4>Study constraints <small class="muted">Optional</small></h4>
    <small class="muted">
      Every trial runs. A candidate can win only if its mean validation scores across all seeds meet
      every constraint. Missing scores and a zero reference mean for a ratio disqualify it. If none
      qualify, the study selects no model.
    </small>
    <fieldset v-for="(row, i) in rows" :key="i">
      <legend>Constraint {{ i + 1 }}</legend>
      <div class="bounds">
        <label class="field">
          Metric
          <Select
            v-model="row.metric"
            :aria-label="'Constraint ' + (i + 1) + ' metric'"
            :options="constraintMetrics"
            option-value="key"
            option-label="label"
          />
        </label>
        <label class="field">
          Comparison
          <Select
            v-model="row.relative"
            :aria-label="'Constraint ' + (i + 1) + ' comparison'"
            :options="modes"
            option-value="relative"
            option-label="label"
          />
        </label>
        <label v-if="row.relative" class="field"
          >Minimum ratio
          <InputText v-model="row.minRatio" inputmode="decimal" placeholder="0.95" required />
        </label>
        <template v-else>
          <label class="field"
            >Minimum
            <InputText v-model="row.min" inputmode="decimal" placeholder="No lower bound" />
          </label>
          <label class="field"
            >Maximum
            <InputText v-model="row.max" inputmode="decimal" placeholder="No upper bound" />
          </label>
        </template>
        <Button
          type="button"
          label="Remove"
          :aria-label="'Remove constraint ' + (i + 1)"
          severity="secondary"
          @click="rows.splice(i, 1)"
        />
      </div>
      <small class="muted" v-if="row.relative"
        >A ratio of 0.95 requires at least 95% of the mean personal frequency score for this
        metric.</small
      >
      <small class="muted" v-else
        >Enter one or both inclusive bounds from 0 to 1. Use 0.2 for 20%.</small
      >
    </fieldset>
    <Button
      type="button"
      label="Add constraint"
      severity="secondary"
      :disabled="rows.length >= maxConstraints"
      @click="rows.push(newConstraint())"
    />
  </section>
</template>

<style scoped>
.constraints {
  display: grid;
  gap: 0.6rem;
  min-width: 0;
}
h4 {
  margin: 0;
}
fieldset {
  min-width: 0;
  margin: 0;
  padding: 0.7rem;
  border: 1px solid var(--color-border);
  border-radius: 7px;
}
legend {
  font-size: 0.85rem;
}
.bounds {
  display: flex;
  flex-wrap: wrap;
  align-items: end;
  gap: 0.6rem;
  margin-bottom: 0.4rem;
}
.bounds .field {
  flex: 1 1 10rem;
  min-width: 0;
}
.bounds .field:nth-child(-n + 2) {
  flex-basis: 16rem;
}
.constraints > button {
  justify-self: start;
}
</style>
