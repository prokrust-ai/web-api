import { create, type JsonObject } from '@bufbuild/protobuf'
import { ResourceSchema } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { expect, test } from 'vitest'
import { studySelection } from '../src/study-comparison'
import { studyParameters, sensitivityGroups, type ParameterPoint } from '../src/study-parameters'

function fixture(models: JsonObject[], seeds = ['44']) {
  const runs = models.map((model, i) =>
    create(ResourceSchema, { name: 'child-' + i, uid: 'uid-' + i, spec: { model } }),
  )
  const trials = runs.map(({ name, uid }, i) => ({
    trainingRun: { name, uid },
    seed: seeds[i % seeds.length],
    candidateIndex: Math.floor(i / seeds.length),
  }))
  const selection = studySelection(create(ResourceSchema, { spec: { seeds }, status: { trials } }))
  return { runs, selection }
}

test('discovers only varying scalar settings in nested resolved models', () => {
  const model = (repeat: number, rate: number, batch: boolean) => ({
    linkTraining: { experts: { repeat, discovery: 1 } },
    learningRate: rate,
    fanout: [16, rate],
    batch,
    layers: [{ width: rate }, { width: repeat }],
  })
  const { runs, selection } = fixture([model(1, 0.1, false), model(0, 0.2, true)])
  const { fields, values } = studyParameters(selection, runs.reverse())
  expect(fields.map((f) => f.label)).toEqual([
    'Repeat',
    'Learning rate',
    'Fanout[1]',
    'Batch',
    'Layers[0] · Width',
    'Layers[1] · Width',
  ])
  expect(values.get(0)).toEqual({
    'linkTraining.experts.repeat': 1,
    learningRate: 0.1,
    'fanout[1]': 0.1,
    batch: false,
    'layers[0].width': 0.1,
    'layers[1].width': 1,
  })
  expect(values.get(1)?.['linkTraining.experts.repeat']).toBe(0)
})

test('keeps only matching pinned runs whose seed configurations agree regardless of key order', () => {
  const a = { width: 2, mode: 'compact' },
    b = { mode: 'compact', width: 2 },
    c = { width: 4, mode: 'full' }
  const { runs, selection } = fixture([a, b, a, c, c, c, a, a, c, c, a], ['44', '67'])
  runs[4]!.uid = 'new-uid'
  runs[6]!.name = 'wrong-name'
  const { values } = studyParameters(selection, runs)
  expect([...values.keys()]).toEqual([0, 4])
})

test('sensitivity fixes every other parameter, separates unlike types and skips missing values', () => {
  const fields = ['repeat', 'seasonality', 'discovery'].map((key) => ({ key, label: key }))
  function point(
    candidate: number,
    repeat: number,
    seasonality: number | string,
    discovery?: number,
  ): ParameterPoint {
    return {
      candidate,
      values: { repeat, seasonality, ...(discovery === undefined ? {} : { discovery }) },
      mean: 1,
      sd: 0,
      samples: [1],
      selected: false,
    }
  }
  const points = [
    point(0, 10, 1, 1),
    point(1, 2, 1, 1),
    point(2, 6, 1, 0.5),
    point(3, 4, '1', 1),
    point(4, 4, 1),
  ]
  const groups = sensitivityGroups(points, fields, 'repeat')
  expect(groups.map((g) => g.points.map((p) => p.candidate))).toEqual([[1, 0], [2], [3]])
  expect(sensitivityGroups(points, fields, 'unknown')).toEqual([])
  expect(sensitivityGroups(points, fields.slice(0, 1), 'repeat')).toHaveLength(1)
})
