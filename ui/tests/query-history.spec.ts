import { expect, test, type Page } from '@playwright/test'
import { mockApi, navigate, resource } from './mock-api'

async function fixture(page: Page, authenticated = true) {
  const access = { id: 'a'.repeat(64), namespace: 'team-a', service_account: 'editor' }
  const mock = await mockApi(
    page,
    (headers, namespace) =>
      authenticated &&
      namespace === access.namespace &&
      headers['x-prokrust-context'] === access.id,
  )
  await page.route('**/auth/providers', (route) =>
    route.fulfill({ json: { providers: [{ id: 'ory', login_url: '/auth/login/ory' }] } }),
  )
  await page.route('**/auth/session', (route) =>
    authenticated
      ? route.fulfill({
          json: {
            identity: {
              provider: 'ory',
              subject: 'history-user',
              email: 'history@example.test',
              groups: [],
            },
            contexts: [access],
            expires_in_seconds: 3600,
          },
        })
      : route.fulfill({ status: 401 }),
  )
  await page.route('**/auth/login/ory', (route) => {
    authenticated = true
    return route.fulfill({ status: 302, headers: { location: '/ui/' } })
  })
  const query = mock.records.PredictionQuery![0]!
  const run = resource('history-run', { queryRef: { name: query.name } })
  run.creationTimestamp = '2026-10-03T08:00:00Z'
  const study = resource('history-study', { template: { queryRef: { name: query.name } } })
  study.status.pinnedInputs = { query: { name: query.name, uid: query.uid } }
  const model = resource('history-model', { trainingRunRef: { name: run.name, uid: run.uid } })
  const prediction = resource('history-prediction', {
    modelSource: { kind: 'Model', name: model.name, expected: { producerUid: model.uid } },
  })
  mock.records.TrainingRun = [run]
  mock.records.TrainingStudy = [study]
  mock.records.Model = [model]
  mock.records.PredictionRun = [prediction]
  return { ...mock, query, run, study, model, prediction }
}

const tabs = (page: Page) => page.getByRole('navigation', { name: 'Query navigation' })
const detail = (page: Page, name: string) => page.getByRole('heading', { name, exact: true })

test('query resource history restores studies, runs, models and predictions through reload', async ({
  page,
}) => {
  const mock = await fixture(page)
  await page.goto('/ui/queries/existing-query/runs?queryUid=existing-query-uid')
  await page
    .getByRole('region', { name: 'Training history' })
    .getByRole('link', { name: /history-study/ })
    .click()
  await expect(page).toHaveURL(
    /\/runs\/study\/history-study\?queryUid=existing-query-uid&uid=history-study-uid$/,
  )
  await expect(detail(page, mock.study.name)).toBeVisible()
  const training = tabs(page).getByRole('link', { name: 'Training', exact: true })
  await expect(training).toHaveAttribute('aria-current', 'page')
  await training.click()
  const history = page.getByRole('region', { name: 'Training history' })
  await history.getByRole('link', { name: /history-run Run/ }).click()
  await expect(detail(page, mock.run.name)).toBeVisible()
  await page.goBack()
  await expect(history).toBeVisible()
  await page.goBack()
  await expect(detail(page, mock.study.name)).toBeVisible()
  await page.goForward()
  await expect(history).toBeVisible()
  await page.goForward()
  await expect(detail(page, mock.run.name)).toBeVisible()
  await page.reload()
  await expect(detail(page, mock.run.name)).toBeVisible()
  await expect(training).toHaveAttribute('aria-current', 'page')
  await tabs(page).getByRole('link', { name: 'Models', exact: true }).click()
  await page.getByRole('button', { name: mock.run.name, exact: true }).click()
  await expect(page).toHaveURL(/\/models\/history-model\?/)
  await page.reload()
  await expect(detail(page, mock.run.name)).toBeVisible()
  await tabs(page).getByRole('link', { name: 'Predictions', exact: true }).click()
  await page.getByRole('button', { name: mock.prediction.name, exact: true }).click()
  await expect(page).toHaveURL(/\/predictions\/run\/history-prediction\?/)
  await page.reload()
  await expect(detail(page, mock.prediction.name)).toBeVisible()
  await page.goBack()
  await expect(detail(page, mock.prediction.name)).toHaveCount(0)
  await page.goForward()
  await expect(detail(page, mock.prediction.name)).toBeVisible()
})

test('Back protects a new prediction draft and cancellation preserves history', async ({
  page,
}) => {
  const mock = await fixture(page)
  await page.goto('/ui/queries/existing-query/predictions?queryUid=existing-query-uid')
  await page.getByRole('button', { name: 'New prediction', exact: true }).click()
  const name = page.getByRole('textbox', { name: 'Name', exact: true })
  await name.fill('unsaved-history')
  let prompts = 0
  page.once('dialog', async (dialog) => {
    prompts++
    await dialog.dismiss()
  })
  await page.goBack()
  await expect(name).toHaveValue('unsaved-history')
  await expect(page).toHaveURL(/create=1/)
  expect(prompts).toBe(1)
  page.once('dialog', async (dialog) => {
    prompts++
    await dialog.accept()
  })
  await page.goBack()
  await expect(name).toHaveCount(0)
  await expect(page).not.toHaveURL(/create=1/)
  expect(prompts).toBe(2)
  await page.goForward()
  await expect(name).toBeEmpty()
  await tabs(page).getByRole('link', { name: 'Predictions', exact: true }).click()
  await page.getByRole('button', { name: mock.prediction.name, exact: true }).click()
  await expect(detail(page, mock.prediction.name)).toBeVisible()
})

test('deep link survives provider sign-in and rejects a recreated identity on reload', async ({
  page,
}) => {
  const mock = await fixture(page, false)
  const path =
    '/ui/queries/existing-query/models/history-model?queryUid=existing-query-uid&uid=history-model-uid'
  await page.goto(path)
  await page.getByRole('button', { name: 'Sign in with SSO' }).click()
  await expect(detail(page, mock.run.name)).toBeVisible()
  await expect(page).toHaveURL(new RegExp(path.replaceAll('?', '\\?') + '$'))
  mock.model.uid = 'recreated-model'
  await page.reload()
  await expect(
    page.getByText('Model identity changed. Select a current model.', { exact: true }),
  ).toBeVisible()
  await expect(detail(page, mock.run.name)).toHaveCount(0)
})

test('query names matching route type segments do not change selected resource kind', async ({
  page,
}) => {
  const mock = await fixture(page)
  mock.query.name = 'study'
  mock.run.spec.queryRef = { name: 'study' }
  await page.goto(
    '/ui/queries/study/runs/run/history-run?queryUid=existing-query-uid&uid=history-run-uid',
  )
  await expect(detail(page, mock.run.name)).toBeVisible()
  mock.query.name = 'endpoint'
  mock.run.spec.queryRef = { name: 'endpoint' }
  await page.goto(
    '/ui/queries/endpoint/predictions/run/history-prediction?queryUid=existing-query-uid&uid=history-prediction-uid',
  )
  await expect(detail(page, mock.prediction.name)).toBeVisible()
})

test('Back across queries and tabs confirms a dirty definition once', async ({ page }) => {
  const mock = await fixture(page)
  const other = resource('other-query', { graphRef: { name: 'commerce' }, pql: 'PREDICT other' })
  mock.records.PredictionQuery!.push(other)
  await page.goto(`/ui/queries/${other.name}/runs?queryUid=${other.uid}`)
  await expect(detail(page, other.name)).toBeVisible()
  const previous = page.url()
  await navigate(page, `/queries/${mock.query.name}/definition?queryUid=${mock.query.uid}`)
  const editor = page.getByRole('textbox', { name: 'Prediction Query Language', exact: true })
  await editor.fill('PREDICT unsaved')
  const prompts: string[] = []
  page.on('dialog', async (dialog) => {
    prompts.push(dialog.message())
    await dialog.accept()
  })
  await page.goBack()
  await expect(page).toHaveURL(previous)
  await expect(detail(page, other.name)).toBeVisible()
  await expect(editor).toHaveCount(0)
  expect(prompts).toEqual(['Leave query? Unsaved changes will be lost.'])
})

test('opening an unpinned query definition pins the UID before editing', async ({ page }) => {
  const { query } = await fixture(page)
  await page.goto(`/ui/queries/${query.name}/runs?queryUid=${query.uid}`)
  await expect(tabs(page)).toBeVisible()
  const previous = page.url()
  await navigate(page, `/queries/${query.name}/definition?from=history#main`)
  const editor = page.getByRole('textbox', { name: 'Prediction Query Language', exact: true })
  await expect(editor).toHaveValue(String(query.spec.pql))
  const url = new URL(page.url())
  expect(url.searchParams.get('queryUid')).toBe(query.uid)
  expect(url.searchParams.get('from')).toBe('history')
  expect(url.hash).toBe('#main')
  await page.goBack()
  await expect(page).toHaveURL(previous)
  await expect(editor).toHaveCount(0)
})

test('standalone prediction creation rejects a recreated model from a pinned link', async ({
  page,
}) => {
  const { model } = await fixture(page)
  const previousUid = model.uid
  model.uid = 'recreated-model'
  await page.goto(`/ui/predict?create=1&model=${model.name}&modelUid=${previousUid}`)
  await expect(page.getByRole('combobox', { name: 'Model input resource' })).toContainText(
    model.name,
  )
  await page.getByRole('textbox', { name: 'Name', exact: true }).fill('standalone-prediction')
  await page
    .getByRole('group', { name: 'Scoring graph input', exact: true })
    .getByLabel('Reference name (may be created later)')
    .fill('future-snapshot')
  await page.getByRole('button', { name: 'Review batch prediction' }).click()
  await expect(
    page.getByRole('alert').filter({ hasText: 'Selected model identity changed.' }),
  ).toBeVisible()
  await expect(page.getByRole('dialog', { name: 'Review creation' })).toHaveCount(0)
})

test('same-title endpoint stays selected until the user opens the pinned model', async ({
  page,
}) => {
  const { run, model, prediction, records, query } = await fixture(page)
  query.status.mode = 'Temporal'
  const endpoint = resource(run.name, {
    ...prediction.spec,
    deploymentMode: 'Standard',
    requestContext: { tables: [{ alias: 'events' }] },
  })
  endpoint.uid = 'endpoint-uid'
  Object.assign(endpoint.status, {
    inferenceServiceRef: { kind: 'InferenceService', name: endpoint.name, uid: 'service-uid' },
    desiredRevisionDigest: 'current',
    availableRevisionDigest: 'current',
  })
  records.InferenceEndpoint = [endpoint]
  await page.addInitScript(() => {
    let copied = ''
    Object.defineProperty(navigator, 'clipboard', {
      value: {
        writeText: async (value: string) => {
          copied = value
        },
        readText: async () => copied,
      },
    })
  })
  await page.goto('/ui/queries/existing-query/predictions?queryUid=existing-query-uid')
  const row = page
    .getByRole('region', { name: 'Endpoints table' })
    .getByRole('row')
    .filter({ hasText: endpoint.name })
  await expect(row).toContainText('Model · ' + model.name)
  await row.getByRole('button', { name: endpoint.name, exact: true }).click()
  const route = /predictions\/endpoint\/history-run\?queryUid=existing-query-uid&uid=endpoint-uid$/
  await expect(page).toHaveURL(route)
  await page.reload()
  const panel = page.getByRole('region', { name: 'Online inference' })
  await expect(panel).toBeVisible()
  await expect(tabs(page).getByRole('link', { name: 'Predictions', exact: true })).toHaveAttribute(
    'aria-current',
    'page',
  )
  await panel.getByRole('button', { name: 'Copy URL' }).click()
  await expect(panel.getByRole('status')).toHaveText('URL copied.')
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(
    'http://history-run-predictor.team-a.svc/v2/models/history-run/infer',
  )
  await panel.getByText('Example request · Python 3').click()
  const example = panel.locator('pre code')
  const comment = '# values["context"] = json.dumps({"events": [event_row]})'
  for (const colorScheme of ['light', 'dark'] as const) {
    await page.emulateMedia({ colorScheme })
    await expect(page.locator('html')).toHaveCSS('color-scheme', colorScheme)
    const colors = new Set([await example.evaluate((el) => getComputedStyle(el).color)])
    for (const token of ['import', '"<entity ID>"', '30', 'print', comment]) {
      const part = example.getByText(token, { exact: true }).first()
      await expect(part).toBeVisible()
      colors.add(await part.evaluate((el) => getComputedStyle(el).color))
    }
    expect(colors.size).toBe(6)
  }
  await panel.getByRole('button', { name: 'Copy example' }).click()
  await expect(panel.getByRole('status')).toHaveText('Example copied.')
  const copied = await page.evaluate(() => navigator.clipboard.readText())
  expect(copied).toBe(await example.textContent())
  expect(copied).toContain('values = {"entity_id": "<entity ID>"}\n')
  expect(copied).toContain(`values["timestamp_ns"] = "<Unix nanoseconds>"\n${comment}\n`)
  expect(copied).toContain('as response:\n    fields = json.load(response)["inputs"]')
  expect(copied).toContain('as response:\n    print(json.load(response))')
  await expect(page).toHaveURL(route)
  await page.getByRole('link', { name: 'View model · ' + model.name }).click()
  await expect(page).toHaveURL(
    /models\/history-model\?queryUid=existing-query-uid&uid=history-model-uid$/,
  )
  await page.goBack()
  await expect(panel).toBeVisible()
  await expect(page).toHaveURL(route)
  await page.setViewportSize({ width: 390, height: 844 })
  await panel.getByText('Example request · Python 3').click()
  await expect(panel.locator('pre')).toBeVisible()
  expect(await panel.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true)
})
