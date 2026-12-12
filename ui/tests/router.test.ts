import { createMemoryHistory } from 'vue-router'
import { describe, expect, it } from 'vitest'
import { createUiRouter, legacyUiLocation } from '../src/router'

describe('legacy UI locations', () => {
  it('preserves resource identity, query parameters and anchors', () => {
    expect(
      legacyUiLocation(
        new URL('https://app.example/ui/?campaign=launch#/data/graphs/commerce?uid=exact#history'),
      ),
    ).toBe('/ui/data/graphs/commerce?campaign=launch&uid=exact#history')
    expect(legacyUiLocation(new URL('https://app.example/ui#/settings/workspace?tab=policy'))).toBe(
      '/ui/settings/workspace?tab=policy',
    )
  })

  it('leaves clean URLs, ordinary anchors and out-of-scope legacy paths alone', () => {
    for (const path of [
      '/ui/data/graphs/commerce?uid=exact#history',
      '/ui/#main',
      '/auth/login/ory#/data',
      '/ui/#//outside.example/data',
      '/ui/#/../healthz',
    ]) {
      expect(legacyUiLocation(new URL(path, 'https://app.example'))).toBeUndefined()
    }
  })
})

describe('clean UI routes', () => {
  const router = createUiRouter(createMemoryHistory('/ui/'))

  it.each([
    ['/data/connections', { collection: 'connections' }],
    [
      '/data/table-snapshots/orders?uid=exact',
      { collection: 'table-snapshots', resourceName: 'orders' },
    ],
    ['/queries/new/definition', { queryName: 'new' }],
    [
      '/queries/commerce/runs/study/baseline',
      { queryName: 'commerce', runType: 'study', resourceName: 'baseline' },
    ],
    ['/queries/commerce/models/model.v2', { queryName: 'commerce', resourceName: 'model.v2' }],
    [
      '/queries/commerce/predictions/endpoint/service',
      { queryName: 'commerce', predictionType: 'endpoint', resourceName: 'service' },
    ],
    ['/train/run/baseline', { runType: 'run', resourceName: 'baseline' }],
    ['/model/model.v2', { resourceName: 'model.v2' }],
    ['/predict/run/scores', { predictionType: 'run', resourceName: 'scores' }],
    ['/settings/workspace/policy', { settingsTab: 'policy' }],
    ['/settings/installation/connectors', { settingsTab: 'connectors' }],
  ])('matches %s under the UI base', (path, params) => {
    const resolved = router.resolve(path)
    expect(resolved.params).toMatchObject(params)
    expect(resolved.href).toBe('/ui' + path)
    expect(resolved.matched.at(-1)?.redirect).toBeUndefined()
  })

  it('keeps create separate from the saved query named new', () => {
    expect(router.resolve('/queries/new').params.queryName).toBeUndefined()
    expect(router.resolve('/queries/new/definition').params.queryName).toBe('new')
    expect(router.resolve('/data/graphs/new?create=1').query.create).toBe('1')
  })
})
