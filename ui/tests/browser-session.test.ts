import { beforeEach, afterEach, expect, test, vi } from 'vitest'
import { Code } from '@connectrpc/connect'
beforeEach(() => {
  vi.resetModules()
  vi.stubGlobal('location', { protocol: 'https:', origin: 'https://ui.example.test' })
})
afterEach(() => vi.unstubAllGlobals())
const response = (namespace = 'tenant', status = 200) =>
  new Response(JSON.stringify({ namespace }), { status })
test('HTTPS login keeps bearer out of subsequent RPC headers and restores namespace', async () => {
  const fetch = vi.fn().mockResolvedValue(response())
  vi.stubGlobal('fetch', fetch)
  const api = await import('../src/api')
  await api.connectBrowser('tenant', 'caller-token')
  expect(api.session.token).toBe('@cookie-session')
  expect(api.options().headers).toEqual({ 'X-Prokrust-CSRF': '1' })
  expect(fetch.mock.calls[0][1].headers.Authorization).toBe('Bearer caller-token')
  expect(api.session.cookieSession).toBe(true)
})
test('failed server logout remains visibly connected and retryable', async () => {
  const fetch = vi
    .fn()
    .mockResolvedValueOnce(response())
    .mockResolvedValueOnce(response('', 503))
    .mockResolvedValueOnce(response(''))
  vi.stubGlobal('fetch', fetch)
  const api = await import('../src/api')
  await api.connectBrowser('tenant', 'caller-token')
  await expect(api.disconnectBrowser()).rejects.toThrow('Server logout failed')
  expect(api.session.cookieSession).toBe(true)
  await api.disconnectBrowser()
  expect(api.session.token).toBe('')
  expect(fetch.mock.calls.filter(([, init]) => init.method === 'DELETE')).toHaveLength(2)
})
test('late restoration cannot resurrect a logged-out workspace', async () => {
  let resolve!: (value: Response) => void
  const pending = new Promise<Response>((r) => {
    resolve = r
  })
  const fetch = vi.fn().mockReturnValueOnce(pending).mockResolvedValue(response(''))
  vi.stubGlobal('fetch', fetch)
  const api = await import('../src/api')
  const restore = api.restoreBrowserSession()
  await Promise.resolve()
  const logout = api.disconnectBrowser()
  resolve(response())
  await Promise.all([restore, logout])
  expect(api.session.token).toBe('')
  expect(fetch.mock.calls.some(([, init]) => init.method === 'DELETE')).toBe(true)
})
test('disconnect during login revokes issued cookie before another auth operation', async () => {
  let resolve!: (value: Response) => void
  const pending = new Promise<Response>((r) => {
    resolve = r
  })
  const fetch = vi.fn().mockReturnValueOnce(pending).mockResolvedValue(response(''))
  vi.stubGlobal('fetch', fetch)
  const api = await import('../src/api')
  const login = api.connectBrowser('tenant', 'caller-token')
  await Promise.resolve()
  api.disconnect()
  resolve(response())
  await login
  expect(api.session.token).toBe('')
  expect(fetch.mock.calls.some(([, init]) => init.method === 'DELETE')).toBe(true)
})

test('switching contexts aborts an open RPC stream and rejects buffered old messages', async () => {
  const first = { id: 'a'.repeat(64), namespace: 'tenant', service_account: 'reader' }
  const second = { id: 'b'.repeat(64), namespace: 'tenant', service_account: 'editor' }
  let controller!: ReadableStreamDefaultController<Uint8Array>
  const body = new ReadableStream<Uint8Array>({
    start: (source) => {
      controller = source
    },
  })
  const fetch = vi
    .fn()
    .mockResolvedValueOnce(
      new Response(
        JSON.stringify({
          identity: {
            issuer: 'https://auth.example.test/',
            provider: 'test',
            subject: 'user',
            email: null,
            groups: [],
          },
          contexts: [first, second],
          expires_in_seconds: 3600,
        }),
      ),
    )
    .mockResolvedValueOnce(
      new Response(body, { headers: { 'content-type': 'application/connect+json' } }),
    )
  vi.stubGlobal('fetch', fetch)
  const api = await import('../src/api')
  try {
    await api.restoreBrowserSession()
    expect(api.selectAccessContext(first.id)).toBe(true)
    api.session.recentQueries.push({
      name: 'private-query',
      uid: 'private-uid',
      title: 'Private title',
    })
    const oldOptions = api.options()
    const stream = api.training.streamTrainingRunLogs(
      { namespace: 'tenant', name: 'run' },
      oldOptions,
    )
    const pending = stream[Symbol.asyncIterator]().next()
    const rejected = expect(pending).rejects.toMatchObject({ code: Code.Canceled })
    await vi.waitFor(() => expect(fetch).toHaveBeenCalledTimes(2))
    expect(api.selectAccessContext(second.id)).toBe(true)
    expect(api.session.recentQueries).toEqual([])
    expect(oldOptions.signal?.aborted).toBe(true)
    expect(api.options().headers).toMatchObject({ 'X-Prokrust-Context': second.id })
    const message = Buffer.from(JSON.stringify({ line: 'private line from old context' }))
    const envelope = Buffer.alloc(5 + message.length)
    envelope.writeUInt32BE(message.length, 1)
    message.copy(envelope, 5)
    controller.enqueue(envelope)
    controller.close()
    await rejected
  } finally {
    api.disconnect()
  }
})

test('OIDC service account verification uses a bearer without cookies and disconnects locally', async () => {
  const fetch = vi.fn().mockResolvedValue(response())
  vi.stubGlobal('fetch', fetch)
  const api = await import('../src/api')
  api.session.providers = [{ id: 'sso', login_url: '/auth/login/sso' }]
  await api.connectBrowser('tenant', 'caller-token')
  expect(fetch).toHaveBeenCalledWith(
    '/auth/service-account/verify',
    expect.objectContaining({
      method: 'POST',
      credentials: 'omit',
      redirect: 'error',
      cache: 'no-store',
      body: JSON.stringify({ namespace: 'tenant' }),
      headers: expect.objectContaining({
        Authorization: 'Bearer caller-token',
        'X-Prokrust-CSRF': '1',
      }),
    }),
  )
  expect(api.options().headers).toEqual({ Authorization: 'Bearer caller-token' })
  expect(api.session.cookieSession).toBe(false)
  await api.disconnectBrowser()
  expect(fetch).toHaveBeenCalledTimes(1)
  expect(api.session.token).toBe('')
})

test('legacy token cookie sessions use workspace titles from establishment and restoration', async () => {
  const fetch = vi
    .fn()
    .mockResolvedValueOnce(
      new Response(JSON.stringify({ namespace: 'tenant', workspace_title: 'Customer analytics' })),
    )
    .mockResolvedValueOnce(
      new Response(JSON.stringify({ namespace: 'tenant', workspace_title: 'Renamed analytics' })),
    )
  vi.stubGlobal('fetch', fetch)
  const api = await import('../src/api')
  await api.connectBrowser('tenant', 'caller-token')
  expect(api.session.workspaceTitle).toBe('Customer analytics')
  expect(api.session.namespace).toBe('tenant')
  await api.restoreBrowserSession()
  expect(api.session.workspaceTitle).toBe('Renamed analytics')
  expect(api.session.namespace).toBe('tenant')
  api.disconnect()
  expect(api.session.workspaceTitle).toBe('')
})
