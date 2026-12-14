import { test, expect } from '@playwright/test'
import { mockApi, resource, signIn, navigate } from './mock-api'

async function fixture(page: Parameters<typeof mockApi>[0]) {
  const mock = await mockApi(page)
  const query = mock.records.PredictionQuery![0]!
  const run = resource('this-query-run', { queryRef: { name: query.name } })
  run.creationTimestamp = '2026-10-03T08:00:00Z'
  const other = resource('unrelated-run', { queryRef: { name: 'other-query' } })
  other.creationTimestamp = run.creationTimestamp
  const model = resource('this-query-model', { trainingRunRef: { name: run.name, uid: run.uid } })
  model.creationTimestamp = '2026-10-04T08:00:00Z'
  const prediction = resource('this-query-prediction', {
    modelSource: { kind: 'Model', name: model.name, expected: { producerUid: model.uid } },
  })
  mock.records.TrainingRun = [run, other]
  mock.records.Model = [model, resource('unrelated-model')]
  mock.records.PredictionRun = [prediction, resource('unrelated-prediction')]
  return { ...mock, query, run, model, prediction }
}

test('query navigation keeps associated runs, models and predictions together', async ({
  page,
}) => {
  const errors: string[] = []
  page.on('pageerror', (e) => errors.push(e.message))
  const mock = await fixture(page)
  await signIn(page)
  await page.getByRole('link', { name: 'Queries', exact: true }).click()
  await page.getByRole('button', { name: mock.query.name, exact: true }).click()
  await expect(
    page
      .getByRole('navigation', { name: 'Workspace navigation' })
      .getByRole('link', { name: 'Queries', exact: true }),
  ).toHaveClass(/router-link-active/)
  const nav = page.getByRole('navigation', { name: 'Query navigation' })
  await expect(
    page.getByRole('heading', { name: mock.query.name, exact: true }).first(),
  ).toBeVisible()
  await expect(page).toHaveURL(
    /models\/this-query-model\?queryUid=existing-query-uid&uid=this-query-model-uid$/,
  )
  await expect(page.getByRole('link', { name: 'Evaluation', exact: true })).toHaveAttribute(
    'aria-current',
    'page',
  )
  const action = page.getByRole('button', {
    name: /^(New training|New prediction|Create predictions)$/,
  })
  const activity = page.getByRole('link', { name: 'Open activity', exact: true })
  const currentSection = nav.locator('a[aria-current="page"]')
  await expect(currentSection).toHaveAccessibleName('Models')
  await expect(action).toHaveAccessibleName('New prediction')
  await expect(page.getByRole('link', { name: 'Back to models' })).toHaveCount(0)
  await expect(activity).toHaveCount(0)
  await nav.getByRole('link', { name: 'Definition', exact: true }).click()
  await expect(currentSection).toHaveAccessibleName('Definition')
  await expect(action).toHaveAccessibleName('New training')
  const graphContext = page.getByRole('region', { name: 'Graph context' })
  await expect(graphContext.getByRole('link', { name: 'commerce' })).toHaveAttribute(
    'href',
    '/ui/data/graphs/commerce?uid=commerce-uid',
  )
  await expect(graphContext.getByText('1 table · 0 relationships')).toBeVisible()
  await nav.getByRole('link', { name: 'Training', exact: true }).click()
  await expect(
    page
      .getByRole('region', { name: 'Training history' })
      .getByRole('link', { name: mock.run.name }),
  ).toBeVisible()
  await expect(page.getByRole('link', { name: 'unrelated-run' })).toHaveCount(0)
  await expect(currentSection).toHaveAccessibleName('Training')
  await expect(action).toHaveAccessibleName('New training')
  await nav.getByRole('link', { name: 'Models', exact: true }).click()
  await expect(page.getByRole('button', { name: mock.run.name, exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'unrelated-model', exact: true })).toHaveCount(0)
  await page.getByRole('button', { name: mock.run.name, exact: true }).click()
  const provenance = page.getByRole('complementary', { name: 'Provenance' })
  await expect(provenance.getByRole('link', { name: mock.run.name })).toHaveAttribute(
    'href',
    /\/runs\/run\/this-query-run\?queryUid=existing-query-uid&uid=this-query-run-uid$/,
  )
  const evaluation = page.getByRole('region', { name: 'Evaluation results', exact: true })
  await expect(evaluation.getByRole('row', { name: /Validation/ })).toContainText('0.25')
  await expect(evaluation.getByRole('row', { name: /^Test/ })).toHaveCount(0)
  await nav.getByRole('link', { name: 'Predictions', exact: true }).click()
  await expect(
    page.getByRole('button', { name: 'this-query-prediction', exact: true }),
  ).toBeVisible()
  await expect(page.getByRole('button', { name: 'unrelated-prediction', exact: true })).toHaveCount(
    0,
  )
  await expect(page.getByRole('main').getByRole('button', { name: /^Refresh/ })).toHaveText([
    'Refresh history',
  ])
  await expect(action).toHaveAccessibleName('New prediction')
  await expect(activity).toHaveCount(0)
  await page.getByRole('button', { name: mock.prediction.name, exact: true }).click()
  await expect(page.getByRole('heading', { name: mock.prediction.name, exact: true })).toBeVisible()
  await expect(currentSection).toHaveAccessibleName('Predictions')
  await expect(action).toHaveCount(0)
  await expect(page.getByRole('link', { name: 'Back to predictions' })).toHaveCount(0)
  await expect(activity).toBeVisible()
  const inspect = new URL((await activity.getAttribute('href'))!, page.url())
  expect(inspect.pathname).toBe('/ui/activity')
  expect(Object.fromEntries(inspect.searchParams)).toMatchObject({
    inspectKind: 'PredictionRun',
    inspectName: mock.prediction.name,
    inspectUid: mock.prediction.uid,
    inspectNamespace: mock.prediction.namespace,
  })
  expect(errors).toEqual([])
})

test('query Activity link uses the destination accent on hover and keyboard focus', async ({
  page,
}) => {
  const { query, prediction } = await fixture(page)
  await signIn(page)
  await navigate(
    page,
    `/queries/${query.name}/predictions/run/${prediction.name}?queryUid=${query.uid}&uid=${prediction.uid}`,
  )
  const activity = page.getByRole('link', { name: 'Open activity' })
  for (const colorScheme of ['light', 'dark'] as const) {
    await page.emulateMedia({ colorScheme })
    const orange = colorScheme === 'dark' ? 'rgb(255, 171, 136)' : 'rgb(165, 53, 16)'
    await activity.hover()
    await expect(activity).toHaveCSS('color', orange)
    await expect(activity.locator('svg')).toHaveCSS('stroke', orange)
    await page.mouse.move(0, 0)
    await activity.focus()
    await page.keyboard.press('Tab')
    await page.keyboard.press('Shift+Tab')
    await expect(activity).toBeFocused()
    await expect(activity).toHaveCSS('color', orange)
    await expect(activity).toHaveCSS('outline-color', orange)
  }
})

test('standalone prediction details return to the list for creation', async ({ page }) => {
  const { prediction } = await fixture(page)
  await signIn(page)
  await navigate(page, `/predict/run/${prediction.name}?uid=${prediction.uid}`)
  await expect(page.getByRole('heading', { name: prediction.name, exact: true })).toBeVisible()
  const create = page.getByRole('button', { name: 'New prediction', exact: true })
  await expect(create).toHaveCount(0)
  await page.getByRole('link', { name: 'Back to predictions' }).click()
  await create.click()
  await expect(page.getByRole('heading', { name: 'New prediction', exact: true })).toBeVisible()
  await expect(create).toHaveCount(0)
})

test('reloading published files clears the previous preview and pagination', async ({ page }) => {
  await fixture(page)
  await signIn(page)
  await navigate(
    page,
    '/queries/existing-query/predictions/run/this-query-prediction?queryUid=existing-query-uid&uid=this-query-prediction-uid',
  )
  const files = page.getByRole('region', { name: 'Published files' })
  await files.getByRole('button', { name: 'Preview rows' }).click()
  await expect(files.getByRole('region', { name: 'Sample rows' })).toBeVisible()
  await files.getByRole('button', { name: 'Next rows' }).click()
  await expect(files.getByRole('button', { name: 'Previous rows' })).toBeEnabled()
  const refresh = files.getByRole('button', { name: 'Refresh files' })
  await expect(refresh).toHaveText('Refresh files')
  await expect(refresh.locator('svg')).toHaveCount(0)
  await refresh.click()
  await expect(files.getByRole('region', { name: 'Sample rows' })).toHaveCount(0)
  await files.getByRole('button', { name: 'Preview rows' }).click()
  await expect(files.getByRole('button', { name: 'Previous rows' })).toBeDisabled()
})

test('query lists traverse pagination and reject a replaced query deep link', async ({ page }) => {
  const mock = await fixture(page)
  const tokens: string[] = []
  await page.route('**/prokrust.api.v1alpha1.TrainingService/ListTrainingRuns', (route) => {
    const token = route.request().postDataJSON().pageToken || ''
    tokens.push(token)
    return route.fulfill({
      json: token ? { resources: [mock.run] } : { resources: [], nextPageToken: 'next' },
    })
  })
  await signIn(page)
  await navigate(page, '/queries/existing-query/runs?queryUid=existing-query-uid')
  await expect(
    page
      .getByRole('region', { name: 'Training history' })
      .getByRole('link', { name: mock.run.name }),
  ).toBeVisible()
  expect(tokens).toEqual(['', 'next'])
  mock.query.uid = 'replacement'
  await navigate(page, '/data')
  await navigate(page, '/queries/existing-query/runs?queryUid=existing-query-uid')
  await expect(page.getByRole('alert')).toContainText('This query was replaced')
  await expect(
    page
      .getByRole('region', { name: 'Training history' })
      .getByRole('link', { name: mock.run.name }),
  ).toHaveCount(0)
})

test('query definition navigation protects unsaved edits', async ({ page }) => {
  await fixture(page)
  await signIn(page)
  await navigate(page, '/queries/existing-query/definition?queryUid=existing-query-uid')
  const pql = page.getByRole('textbox', { name: 'Prediction Query Language', exact: true })
  await pql.fill('PREDICT changed.amount FOR EACH orders.order_id')
  page.once('dialog', (dialog) => dialog.dismiss())
  await page
    .getByRole('navigation', { name: 'Query navigation' })
    .getByRole('link', { name: 'Training' })
    .click()
  await expect(pql).toHaveValue('PREDICT changed.amount FOR EACH orders.order_id')
  page.once('dialog', (dialog) => dialog.accept())
  await page
    .getByRole('navigation', { name: 'Query navigation' })
    .getByRole('link', { name: 'Training' })
    .click()
  await expect(page).toHaveURL(/\/runs\?queryUid=/)
})

test('a retained model links to its training query while an explicit scoring query owns the batch', async ({
  page,
}) => {
  const mock = await fixture(page)
  const scoring = resource('scoring-query', mock.query.spec)
  mock.records.PredictionQuery!.push(scoring)
  mock.records.TrainingRun = []
  mock.model.status.trainingQueryRef = { name: mock.query.name, uid: mock.query.uid }
  const batch = mock.records.PredictionRun![0]!
  batch.spec.queryRef = { name: scoring.name }
  Object.assign(batch, {
    labels: { 'ml.prokrust.ai/query-uid': scoring.uid },
    annotations: {
      'ml.prokrust.ai/query-ref': JSON.stringify({
        name: scoring.name,
        uid: scoring.uid,
        generation: 1,
        semanticDigest: scoring.status.semanticDigest,
      }),
    },
  })

  await signIn(page)
  await navigate(page, '/queries/existing-query/models?queryUid=existing-query-uid')
  await page.getByRole('button', { name: mock.run.name, exact: true }).click()
  const provenance = page.getByRole('complementary', { name: 'Provenance' })
  await expect(provenance.getByRole('link', { name: mock.run.name })).toHaveCount(0)
  await expect(page.getByRole('link', { name: 'Training history', exact: true })).toBeVisible()
  await expect(provenance.getByRole('link', { name: mock.query.name })).toHaveAttribute(
    'href',
    /\/queries\/existing-query\/definition\?queryUid=existing-query-uid$/,
  )
  await navigate(page, '/queries/existing-query/predictions?queryUid=existing-query-uid')
  await expect(page.getByRole('heading', { name: 'Predictions', exact: true })).toBeVisible()
  const entry = page.getByRole('button', { name: batch.name, exact: true })
  await expect(entry).toHaveCount(0)
  await navigate(page, '/queries/scoring-query/predictions?queryUid=scoring-query-uid')
  await expect(entry).toBeVisible()
})

test('active training opens first and narrow query sections support keyboard navigation', async ({
  page,
}) => {
  const { query, run, model } = await fixture(page)
  run.status.phase = 'Running'
  run.status.conditions[0].status = 'False'
  Object.assign(run, { annotations: { 'prokrust.ai/title': 'Active forecast' } })
  Object.assign(model, { annotations: { 'prokrust.ai/title': 'Saved forecast' } })
  await signIn(page)
  await page.setViewportSize({ width: 390, height: 844 })
  await navigate(page, '/queries/' + query.name + '?queryUid=' + query.uid)
  await expect(page.getByRole('heading', { name: 'Active forecast', exact: true })).toBeVisible()
  await expect(page.getByRole('link', { name: 'Charts', exact: true })).toHaveAttribute(
    'aria-current',
    'page',
  )
  const nav = page.getByRole('navigation', { name: 'Query navigation' })
  const trigger = page.getByRole('button', { name: 'Menu', exact: true })
  const menu = page.getByRole('dialog', { name: 'Workspace menu' })
  await expect(nav).toBeHidden()
  await trigger.press('Enter')
  await expect(menu.getByRole('navigation', { name: 'Query navigation' })).toBeVisible()
  await expect(page.getByRole('button', { name: 'History', exact: true })).toHaveCount(0)
  for (const name of ['Training', 'Models', 'Predictions', 'Definition']) {
    await expect(nav.getByRole('link', { name, exact: true })).toBeVisible()
  }
  const models = nav.getByRole('link', { name: 'Models', exact: true })
  await models.press('Enter')
  await expect(menu).toBeHidden()
  const row = page.getByRole('button', { name: 'Saved forecast', exact: true })
  await row.press('Enter')
  await expect(page.getByRole('heading', { name: 'Saved forecast', exact: true })).toBeVisible()
  await trigger.press('Enter')
  await expect(models).toHaveAttribute('aria-current', 'page')
  await page.keyboard.press('Escape')
  await expect(trigger).toBeFocused()
  await page.getByRole('link', { name: 'Details', exact: true }).click()
  await expect(page.getByText(model.name, { exact: true })).toBeVisible()
  await page.goBack()
  await expect(page.getByRole('link', { name: 'Evaluation', exact: true })).toHaveAttribute(
    'aria-current',
    'page',
  )
  await page.goBack()
  await expect(row).toBeVisible()
  await page.goBack()
  await expect(page.getByRole('heading', { name: 'Active forecast', exact: true })).toBeVisible()
})

test('an older model diagnostics link continues to its exact run, preserving attempt and view', async ({
  page,
}) => {
  const { query, model, run } = await fixture(page)
  await signIn(page)
  await navigate(
    page,
    '/queries/' +
      query.name +
      '/models/' +
      model.name +
      '?queryUid=' +
      query.uid +
      '&uid=' +
      model.uid +
      '&view=diagnostics&attempt=recorded',
  )
  await expect(page.getByRole('link', { name: 'Charts', exact: true })).toHaveAttribute(
    'aria-current',
    'page',
  )
  const url = new URL(page.url())
  expect(url.pathname).toEqual('/ui/queries/' + query.name + '/runs/run/' + run.name)
  expect(url.searchParams.get('uid')).toBe(run.uid)
  expect(url.searchParams.get('attempt')).toBe('recorded')
  expect(url.searchParams.get('view')).toBe('diagnostics')
})

test('history distinguishes repeated titles and labels the prediction with its pinned model', async ({
  page,
}) => {
  const { records, query, run, model } = await fixture(page)
  const second = resource('another-query-run', { queryRef: { name: query.name } })
  second.creationTimestamp = run.creationTimestamp
  records.TrainingRun!.push(second)
  for (const item of [run, second])
    Object.assign(item, { annotations: { 'prokrust.ai/title': 'Forecast' } })
  Object.assign(model, { annotations: { 'prokrust.ai/title': 'Published forecast' } })
  await signIn(page)
  await navigate(page, '/queries/' + query.name + '/runs?queryUid=' + query.uid)
  const history = page.getByRole('region', { name: 'Training history' })
  for (const item of [run, second]) {
    const entry = history.locator('a[href*="/runs/run/' + item.name + '"]')
    await expect(entry).toContainText('Forecast')
    await expect(entry).toContainText(item.name)
    await expect(entry).toHaveAttribute('href', new RegExp('uid=' + item.uid + '$'))
  }
  await page.getByRole('link', { name: 'Predictions', exact: true }).click()
  const prediction = page.getByRole('row').filter({ hasText: 'this-query-prediction' })
  await expect(prediction).toContainText('Model · Published forecast')
})

test('refreshing model history removes its source link when the run was replaced', async ({
  page,
}) => {
  const { query, run, model } = await fixture(page)
  model.status.trainingQueryRef = { name: query.name, uid: query.uid }
  await signIn(page)
  await navigate(
    page,
    '/queries/' +
      query.name +
      '/models/' +
      model.name +
      '?queryUid=' +
      query.uid +
      '&uid=' +
      model.uid,
  )
  const provenance = page.getByRole('complementary', { name: 'Provenance' })
  const source = provenance.getByRole('link', { name: run.name })
  const saved = page.getByRole('link', { name: 'Training history', exact: true })
  await expect(source).toBeVisible()
  await expect(saved).toHaveCount(0)
  run.uid = 'replacement-uid'
  await page.getByRole('button', { name: 'Refresh history' }).click()
  await expect(source).toHaveCount(0)
  await expect(saved).toBeVisible()
})

test('long prediction previews scroll with the page and keep wide columns inside the table', async ({
  page,
}) => {
  const { query, prediction, records, run } = await fixture(page)
  Object.assign(query, { annotations: { 'prokrust.ai/title': 'personal-recommendations-90d' } })
  for (let n = 0; n < 24; n++) {
    const other = resource('recommendations-training-run-' + n, run.spec)
    other.creationTimestamp = run.creationTimestamp
    records.TrainingRun!.push(other)
  }
  const candidates = Array.from({ length: 20 }, (_, i) => ({
    candidate_key: String(i + 23659),
    score: '0.0023659',
    rank: String(i + 1),
  }))
  const value = JSON.stringify(candidates)
  const items = candidates.map((item) => ({ items: Object.values(item).map((text) => ({ text })) }))
  await page.route('**/PreviewPredictionRun', async (route) => {
    const { rowOffset, rowLimit } = route.request().postDataJSON()
    const start = Number(rowOffset || 0)
    const end = start + rowLimit
    await route.fulfill({
      json: {
        columns: [
          { name: 'entity_key', dataType: 'int64' },
          { name: 'observation_time', dataType: 'timestamp_ns_utc' },
          {
            name: 'candidates',
            dataType: 'list<struct<"candidate_key":int64,"score":float32,"rank":uint32>>',
          },
        ],
        rows: Array.from({ length: rowLimit }, (_, i) => ({
          values: [{ text: String(start + i + 1) }, { text: '1759708800000000000' }, { items }],
        })),
        totalRows: '20',
        nextRowOffset: String(end),
        hasMore: end < 20,
      },
    })
  })
  await signIn(page)
  await navigate(
    page,
    `/queries/${query.name}/predictions/run/${prediction.name}?queryUid=${query.uid}&uid=${prediction.uid}`,
  )
  const files = page.getByRole('region', { name: 'Published files' })
  const table = files.getByRole('region', { name: 'Sample rows' })
  await expect(page.getByRole('link', { name: 'Results', exact: true })).toHaveAttribute(
    'aria-current',
    'page',
  )
  await files.getByRole('button', { name: 'Preview rows' }).click()
  await expect(files.getByText('Rows 1–10 of 20')).toBeVisible()
  await expect(page.getByRole('link', { name: 'Training', exact: true })).toContainText('25')
  const docs = page.getByRole('link', { name: 'Documentation' })
  await expect(docs).toBeInViewport({ ratio: 1 })
  await page.evaluate(() => window.scrollTo(0, 300))
  await expect(docs).toBeInViewport({ ratio: 1 })
  await page.evaluate(() => window.scrollTo(0, 0))
  for (const width of [1440, 390, 320]) {
    await page.setViewportSize({ width, height: 800 })
    const historyRefresh = page.getByRole('button', { name: 'Refresh history' })
    if (width > 700) {
      await expect(historyRefresh).toHaveText('Refresh history')
      const title = (await page.getByRole('heading', { level: 1 }).boundingBox())!
      const refresh = (await historyRefresh.boundingBox())!
      const refreshCenter = refresh.y + refresh.height / 2
      expect(refreshCenter).toBeGreaterThan(title.y)
      expect(refreshCenter).toBeLessThan(title.y + title.height)
    } else {
      const trail = page.getByRole('navigation', { name: 'Query breadcrumb' })
      await expect(trail.getByRole('heading', { level: 2 })).toHaveText(prediction.name)
      await expect(trail.getByRole('link')).toHaveAttribute(
        'href',
        `/ui/queries/${query.name}/predictions?queryUid=${query.uid}`,
      )
      await expect(historyRefresh).toBeHidden()
      await expect(trail.locator('svg, img')).toHaveCount(0)
      expect((await trail.boundingBox())!.height).toBeLessThanOrEqual(45)
      const actions = trail.getByRole('button', { name: 'Actions' })
      await actions.click()
      await expect(historyRefresh).toBeVisible()
      await expect(page.getByRole('button', { name: 'Refresh details' })).toHaveText(
        'Refresh details',
      )
      await expect(page.getByRole('link', { name: 'Open activity' })).toHaveAttribute(
        'href',
        /inspectUid=this-query-prediction-uid/,
      )
      await expect(page.getByRole('link', { name: /^Model ·/ })).toHaveAttribute(
        'href',
        /models\/this-query-model\?queryUid=existing-query-uid&uid=this-query-model-uid$/,
      )
      await historyRefresh.press('Escape')
      await expect(actions).toBeFocused()
      await expect(actions).toHaveAttribute('aria-expanded', 'false')
    }
    await expect(table.getByRole('rowheader')).toHaveCount(10)
    expect(
      await page.getByRole('main').evaluate((main) =>
        Array.from(main.querySelectorAll('*'))
          .filter(
            (el) =>
              /^(auto|scroll)$/.test(getComputedStyle(el).overflowY) &&
              el.scrollHeight > el.clientHeight + 1,
          )
          .map((el) => el.className),
      ),
    ).toEqual([])
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
  }
  expect(await table.evaluate((el) => el.scrollWidth > el.clientWidth)).toBe(true)
  await files.getByRole('button', { name: 'Next rows' }).click()
  await expect(table.getByRole('rowheader', { name: '11', exact: true })).toBeInViewport()
  await files.getByRole('button', { name: 'Previous rows' }).click()
  await expect(table.getByRole('rowheader', { name: '1', exact: true })).toBeInViewport()
  await table
    .getByRole('button', { name: 'Inspect full value at row 1, column candidates' })
    .click()
  await expect(page.getByLabel('Exact sample value')).toHaveText(value)
  await page.getByRole('button', { name: 'Close value' }).click()
  await page.getByRole('link', { name: 'Details', exact: true }).click()
  await expect(files).toHaveCount(0)
  await expect(page.getByText('Resource specification and status')).toBeVisible()
})

test('phone actions follow the selected result and keep model identity when creating', async ({
  page,
}) => {
  const { query, model, prediction } = await fixture(page)
  await page.route('**/prokrust.api.v1alpha1.CatalogService/SetResourceTitle', (route) => {
    const body = route.request().postDataJSON()
    expect(body).toMatchObject({ kind: 'PredictionRun', uid: prediction.uid })
    Object.assign(prediction, {
      resourceVersion: '2',
      annotations: { 'prokrust.ai/title': body.title },
    })
    return route.fulfill({ json: prediction })
  })
  const errors: string[] = []
  page.on('pageerror', (error) => errors.push(error.message))
  await page.setViewportSize({ width: 320, height: 760 })
  await signIn(page)
  await navigate(page, `/queries/${query.name}/predictions?queryUid=${query.uid}`)
  const trail = page.getByRole('navigation', { name: 'Query breadcrumb' })
  const actions = trail.getByRole('button', { name: 'Actions' })
  const create = page.getByRole('button', { name: 'New prediction', exact: true })
  await expect(trail.locator('svg')).toHaveCount(0)
  await expect(create).toBeVisible()
  await page.getByRole('button', { name: prediction.name, exact: true }).click()
  await expect(trail.getByRole('heading', { level: 2 })).toHaveText(prediction.name)
  await actions.click()
  await page.getByRole('button', { name: 'Edit title for ' + prediction.name, exact: true }).click()
  await page.getByLabel('Display title').fill('December scores')
  await page.getByRole('button', { name: 'Save title' }).click()
  await expect(trail.getByRole('heading', { level: 2 })).toHaveText('December scores')
  await trail.getByRole('link').click()
  await expect(actions).toHaveAttribute('aria-expanded', 'false')
  await page.getByRole('button', { name: 'December scores', exact: true }).click()
  await actions.click()
  await page.getByRole('link', { name: /^Model ·/ }).click()
  await expect(trail.getByRole('heading', { level: 2 })).toHaveText('this-query-run')
  await expect(actions).toHaveAttribute('aria-expanded', 'false')
  await page.setViewportSize({ width: 1280, height: 800 })
  await expect(trail).toBeHidden()
  await expect(create).toBeVisible()
  await page.setViewportSize({ width: 390, height: 844 })
  await actions.click()
  await create.click()
  await expect(page).toHaveURL(/create=1/)
  expect(new URL(page.url()).searchParams.get('modelUid')).toBe(model.uid)
  await expect(create).toHaveCount(0)
  expect(errors).toEqual([])
})

test('batch completion replaces live controls with results while endpoints keep their status', async ({
  page,
}) => {
  const { query, prediction, records } = await fixture(page)
  const endpoint = resource('forecast-api', prediction.spec)
  records.InferenceEndpoint = [endpoint]
  prediction.status.phase = 'Running'
  prediction.status.conditions[0].status = 'False'
  await signIn(page)
  await navigate(
    page,
    `/queries/${query.name}/predictions/run/${prediction.name}?queryUid=${query.uid}&uid=${prediction.uid}`,
  )
  const cancel = page.getByRole('button', { name: 'Cancel run', exact: true })
  const logs = page.getByRole('heading', { name: 'Live Pod logs' })
  const files = page.getByRole('region', { name: 'Published files' })
  await expect(cancel).toBeVisible()
  await expect(files).toHaveCount(0)
  await page.getByRole('button', { name: 'View run logs' }).click()
  await expect(logs).toBeVisible()
  prediction.status.phase = 'Ready'
  prediction.status.conditions[0].status = 'True'
  await expect(files).toBeVisible({ timeout: 8000 })
  await expect(cancel).toHaveCount(0)
  await page.getByRole('link', { name: 'Details', exact: true }).click()
  await expect(logs).toHaveCount(0)
  await page.getByRole('link', { name: 'Predictions', exact: true }).click()
  await page.getByRole('button', { name: endpoint.name, exact: true }).click()
  await expect(page.getByRole('heading', { name: endpoint.name, exact: true })).toBeVisible()
  await expect(page.getByRole('link', { name: 'Open activity' })).toHaveAttribute(
    'href',
    /inspectKind=InferenceEndpoint/,
  )
  await expect(page.getByText('Resource specification and status')).toBeVisible()
  await expect(page.getByRole('link', { name: 'Results', exact: true })).toHaveCount(0)
  await expect(page.getByRole('button', { name: 'New prediction', exact: true })).toHaveCount(0)
  await page.setViewportSize({ width: 390, height: 844 })
  const trail = page.getByRole('navigation', { name: 'Query breadcrumb' })
  await expect(trail.getByRole('heading', { level: 2 })).toHaveText(endpoint.name)
  await trail.getByRole('button', { name: 'Actions' }).click()
  await expect(page.getByRole('link', { name: 'Open activity' })).toHaveAttribute(
    'href',
    /inspectKind=InferenceEndpoint/,
  )
})
