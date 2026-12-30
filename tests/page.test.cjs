const assert = require('node:assert/strict')
const { readFileSync } = require('node:fs')
const { join } = require('node:path')
const { test } = require('node:test')
const { runInNewContext } = require('node:vm')

const source = readFileSync(join(__dirname, '../web/page.js'), 'utf8')

function mount(locale = 'zh', settings = {}, secretsConfigured = []) {
  let page
  let poll
  let settingsRegistration
  let redirect = ''
  let next = { connection_state: 'Online', last_error: 'None', device_id: 'dev_test' }
  const mounted = []
  const components = {}
  const runtime = {
    vue: {
      computed: (get) => ({ get value() { return get() } }),
      shallowRef: (value) => ({ value }),
      defineComponent: (component) => { components[component.name] = component; return component },
      h: (type, props, children) => {
        if (children === undefined && (typeof props === 'string' || Array.isArray(props))) {
          children = props
          props = {}
        }
        return { type, props: props || {}, children }
      },
      onMounted: (callback) => mounted.push(callback),
      onBeforeUnmount: () => {},
    },
    naive: Object.fromEntries(['NAlert', 'NButton', 'NInput', 'NInputNumber', 'NSelect', 'NSpin', 'NSwitch', 'NTag'].map((name) => [name, name])),
    i18n: { createMessages: (messages) => {
      // The host accepts flat string catalogs and translates through a proxy.
      for (const catalog of Object.values(messages)) {
        for (const value of Object.values(catalog)) assert.equal(typeof value, 'string')
      }
      return new Proxy({}, { get: (_, key) => messages[locale][key] || messages.en[key] || key })
    } },
    register: (_, entry) => { page = entry.component },
  }
  runInNewContext(source, {
    window: {
      OneKVMPluginUI: { v1: runtime },
      setInterval: (callback) => { poll = callback; return 1 },
      clearInterval: () => {},
      location: { origin: 'https://device.example.test', assign: url => { redirect = url } },
    },
    URL, Error, Date,
  })
  const host = {
    extension: { value: { settings, secrets_configured: secretsConfigured } },
    registerSettings: (registration) => { settingsRegistration = registration; return () => {} },
    invoke: async () => {
      if (next instanceof Error) throw next
      return { response: next }
    },
    saveSettings: async () => true,
  }
  const render = page.setup({ host })
  mounted.forEach((callback) => callback())
  return {
    components, render, host,
    get redirect() { return redirect },
    get settingsRegistration() { return settingsRegistration },
    async update(status) {
      await new Promise(setImmediate)
      next = status
      poll()
      await new Promise(setImmediate)
    },
    problem() {
      return render().children.find((node) => node && node.type.name === 'OneKVMCloudConnectionProblem')?.props.problem
    },
  }
}

function pageComponent(app, name) {
  return app.render().children.find((node) => node?.type?.name === name)
}

test('actual legacy timeout is explained in every locale, with diagnostics collapsed', async () => {
  const raw = 'cloud request failed: error sending request for url (https://cloud.example.test/.well-known/onekvm-cloud): operation timed out'
  const titles = { zh: '云端连接超时', 'zh-TW': '雲端連線逾時', en: 'Cloud connection timed out' }
  for (const [locale, title] of Object.entries(titles)) {
    const app = mount(locale)
    await app.update({ connection_state: 'Offline', last_error: raw })
    const problem = app.problem()
    assert.equal(problem.title, title)
    assert.equal(problem.type, 'warning')
    assert.equal(problem.retrying, true)
    const alert = app.components.OneKVMCloudConnectionProblem.setup({ problem, loading: false }, { emit() {} })()
    assert.equal(alert.props.role, 'alert')
    const details = alert.children.default().find((node) => node && node.type === 'details')
    assert.equal(details.props.open, undefined)
    assert.equal(details.children[1].children, raw)
    await app.update({ connection_state: 'Online', last_error: 'None', error_code: '' })
    assert.equal(app.problem(), undefined)
  }
})

test('structured server codes take precedence over misleading text', async () => {
  const app = mount()
  await app.update({ last_error: 'request timed out', error_code: 'authentication_failed' })
  assert.equal(app.problem().title, '设备授权未通过')
  assert.equal(app.problem().retrying, false)
  await app.update({ last_error: 'HTTP 401 (invalid_enrollment)' })
  assert.equal(app.problem().title, '绑定码无效或已过期')
  await app.update({ last_error: 'HTTP 502 (unknown_error)' })
  assert.equal(app.problem().title, '云服务暂时不可用')
  await app.update({ last_error: 'unexpected future error', error_code: 'future_code' })
  assert.equal(app.problem().title, '云端连接遇到问题')
  await app.update({ last_error: 'Cloudflare Access rejected the service identity', error_code: 'access_authentication_failed' })
  assert.equal(app.problem().title, 'Cloudflare Access 拒绝了连接')
  assert.equal(app.problem().retrying, false)
})

test('status retrieval failures clear after recovery without inventing a cloud outage', async () => {
  const app = mount()
  await app.update(new Error('plugin not running'))
  assert.equal(app.problem().title, '暂时无法获取连接状态')
  assert.equal(app.problem().retrying, false)
  await app.update({ connection_state: 'Online', last_error: 'None' })
  assert.equal(app.problem(), undefined)
})

test('offline and authentication states are translated and have the correct severity', async () => {
  const app = mount()
  for (const [state, label, type] of [['Offline', '暂时离线', 'warning'], ['Authentication failed', '设备授权失效', 'error']]) {
    const render = app.components.OneKVMCloudConnectionStatus.setup({ status: { connection_state: state }, loading: false }, { emit() {} })
    const tag = render().children[0].children[0].children[1].children[0]
    assert.equal(tag.children.default(), label)
    assert.equal(tag.props.type, type)
  }
})

test('cloud sign-in failures survive background status polling', async () => {
  const app = mount('zh', {
    endpoint_mode: 'official',
    service_enabled: true,
    cloudflare_access_enabled: true,
    cloudflare_access_client_id: 'fixture-client',
    heartbeat_seconds: 30,
  }, ['/cloudflare_access_client_secret'])
  await app.update({ connection_state: 'Waiting for OneKVM Cloud sign-in', last_error: 'None' })
  app.host.invoke = async (method) => {
    if (method === 'begin_oauth') throw new Error('authorization unavailable')
    return { connection_state: 'Waiting for OneKVM Cloud sign-in', last_error: 'None' }
  }
  const fields = app.render().children.find((node) => node?.type.name === 'OneKVMCloudDeviceFields')
  fields.props.onOauth()
  await new Promise(setImmediate)
  assert.equal(app.problem().title, '未能开始云端登录')
  await app.update({ last_error: 'None' })
  assert.equal(app.problem().title, '未能开始云端登录')
})

test('official browser authorization and the app link stay on cloud.onekvm.org', async () => {
  const app = mount('en', { endpoint_mode: 'official' })
  const status = { active_endpoint: 'https://cloud.onekvm.org/', connected_via: 'https://fixture-edge.onekvm.org/', enrolled: false }
  await app.update(status)
  const begin = async (authorize_url) => {
    app.host.invoke = async () => ({ response: { authorize_url } })
    pageComponent(app, 'OneKVMCloudDeviceFields').props.onOauth()
    await new Promise(setImmediate)
  }
  await begin('https://previous.example.test/app?device_oauth=1')
  assert.equal(app.redirect, '')
  await begin('https://fixture-edge.onekvm.org/app?device_oauth=1')
  assert.equal(app.redirect, '')
  await begin('https://cloud.onekvm.org/app?device_oauth=1')
  assert.equal(app.redirect, 'https://cloud.onekvm.org/app?device_oauth=1')

  const connected = mount('en', { endpoint_mode: 'official' })
  await connected.update({ ...status, enrolled: true, web_app_url: 'https://previous.example.test/app' })
  assert.equal(pageComponent(connected, 'OneKVMCloudConnectedActions').props.appUrl, 'https://cloud.onekvm.org/app')
  const panel = connected.components.OneKVMCloudConnectionStatus.setup({ status }, { emit() {} })()
  assert.equal(panel.children[1].children[1].children[1].children, status.connected_via)
  assert.equal(pageComponent(connected, 'OneKVMCloudDeviceFields'), undefined)
})

test('a lost binding result requires review before a new code in every language', async () => {
  const titles = { zh: '无法确认绑定结果', 'zh-TW': '無法確認綁定結果', en: 'Could not confirm device enrollment' }
  for (const [locale, title] of Object.entries(titles)) {
    const app = mount(locale)
    await app.update({ last_error: 'unknown receipt', error_code: 'enrollment_uncertain' })
    assert.equal(app.problem().title, title)
    assert.equal(app.problem().retrying, false)
    assert.match(app.problem().detail, /OneKVM Cloud/)
  }
})

test('an enrolled device hides registration settings until changing service', async () => {
  const app = mount('zh', { endpoint_mode: 'official', service_enabled: true, heartbeat_seconds: 30 })
  await app.update({
    connection_state: 'Online',
    active_endpoint: 'https://cloud.onekvm.org/',
    enrolled: true,
    device_id: '—',
    last_error: 'None',
  })

  assert.ok(pageComponent(app, 'OneKVMCloudConnectedActions'))
  assert.equal(pageComponent(app, 'OneKVMCloudEndpointFields'), undefined)
  assert.equal(pageComponent(app, 'OneKVMCloudDeviceFields'), undefined)

  pageComponent(app, 'OneKVMCloudConnectedActions').props.onConfigure()
  assert.ok(pageComponent(app, 'OneKVMCloudEndpointFields'))
  assert.ok(pageComponent(app, 'OneKVMCloudDeviceFields'))
  const editor = pageComponent(app, 'OneKVMCloudConnectionEditorIntro')
  assert.equal(editor.props.canCancel, true)

  editor.props.onCancel()
  assert.ok(pageComponent(app, 'OneKVMCloudConnectedActions'))
  assert.equal(pageComponent(app, 'OneKVMCloudEndpointFields'), undefined)
})

test('legacy status keeps the enrolled view during an in-place upgrade', async () => {
  const app = mount('zh', { endpoint_mode: 'official', service_enabled: true, heartbeat_seconds: 30 })
  await app.update({
    connection_state: 'Online',
    active_endpoint: 'https://cloud.onekvm.org/',
    device_id: 'dev_legacy',
    last_error: 'None',
  })

  assert.ok(pageComponent(app, 'OneKVMCloudConnectedActions'))
  assert.equal(pageComponent(app, 'OneKVMCloudEndpointFields'), undefined)
})

test('an unregistered device immediately shows the enrollment flow', async () => {
  const app = mount('zh', { endpoint_mode: 'official', service_enabled: true, heartbeat_seconds: 30 })
  await app.update({
    connection_state: 'Waiting for OneKVM Cloud sign-in',
    active_endpoint: 'https://cloud.onekvm.org/',
    enrolled: false,
    device_id: '—',
    last_error: 'None',
  })

  assert.equal(pageComponent(app, 'OneKVMCloudConnectedActions'), undefined)
  assert.ok(pageComponent(app, 'OneKVMCloudEndpointFields'))
  assert.ok(pageComponent(app, 'OneKVMCloudDeviceFields'))
})

test('enrollment from a previous endpoint does not hide the configured endpoint flow', async () => {
  const app = mount('zh', { endpoint_mode: 'official', service_enabled: true, heartbeat_seconds: 30 })
  await app.update({
    connection_state: 'Online',
    active_endpoint: 'https://cloud.example.test/',
    enrolled: true,
    device_id: 'dev_previous',
    last_error: 'None',
  })

  assert.equal(pageComponent(app, 'OneKVMCloudConnectedActions'), undefined)
  assert.ok(pageComponent(app, 'OneKVMCloudEndpointFields'))
})

test('Access credentials are retained on the original service until explicitly replaced', async () => {
  const app = mount('zh', {
    endpoint_mode: 'official',
    service_enabled: true,
    cloudflare_access_enabled: true,
    cloudflare_access_origin: 'https://cloud.onekvm.org',
    cloudflare_access_client_id: 'fixture-client',
    heartbeat_seconds: 30,
  }, ['/cloudflare_access_client_secret'])
  await app.update({
    connection_state: 'Waiting for OneKVM Cloud sign-in',
    active_endpoint: 'https://cloud.onekvm.org/',
    enrolled: false,
    device_access: 'cloudflare-access',
    device_id: '—',
    last_error: 'None',
  })

  let fields = pageComponent(app, 'OneKVMCloudEndpointFields')
  assert.equal(fields.props.accessSecretConfigured, true)
  assert.equal(fields.props.accessReady, true)
  assert.equal(app.settingsRegistration.valid.value, true)
  assert.equal(app.settingsRegistration.collect().cloudflare_access_client_secret, undefined)

  fields.props['onUpdate:accessClientId']('fixture-client-next')
  assert.equal(app.settingsRegistration.valid.value, false)
  fields = pageComponent(app, 'OneKVMCloudEndpointFields')
  assert.equal(fields.props.accessReady, false)
  fields.props['onUpdate:accessClientSecret']('fixture-secret-next')
  assert.equal(app.settingsRegistration.valid.value, true)
  assert.equal(pageComponent(app, 'OneKVMCloudEndpointFields').props.accessReady, true)
  const settings = app.settingsRegistration.collect()
  assert.equal(settings.service_enabled, true)
  assert.equal(settings.endpoint_mode, 'official')
  assert.equal(settings.custom_endpoint, '')
  assert.equal(settings.cloudflare_access_enabled, true)
  assert.equal(settings.cloudflare_access_client_id, 'fixture-client-next')
  assert.equal(settings.cloudflare_access_client_secret, 'fixture-secret-next')
  assert.equal(settings.cloudflare_access_origin, 'https://cloud.onekvm.org')
  assert.equal(settings.heartbeat_seconds, 30)
})

test('upgrades ignore unscoped Access credentials and old bindings on the official endpoint', async () => {
  for (const oldOrigin of ['', 'https://previous.example.test']) {
    const app = mount('zh', {
      endpoint_mode: 'official',
      service_enabled: true,
      cloudflare_access_enabled: true,
      cloudflare_access_origin: oldOrigin,
      cloudflare_access_client_id: 'fixture-client-old',
      enrollment_origin: oldOrigin,
      heartbeat_seconds: 30,
    }, ['/cloudflare_access_client_secret', '/enrollment_code'])
    await app.update({
      active_endpoint: 'https://previous.example.test/', device_access: 'cloudflare-access',
      enrolled: true, device_id: 'dev_old', last_error: 'None',
    })
    assert.equal(pageComponent(app, 'OneKVMCloudConnectedActions'), undefined)
    const fields = () => pageComponent(app, 'OneKVMCloudEndpointFields').props
    const device = () => pageComponent(app, 'OneKVMCloudDeviceFields').props
    assert.equal(fields().accessRequired, false)
    await app.update({ active_endpoint: 'https://cloud.onekvm.org/', enrolled: false, device_access: 'none' })
    assert.equal(fields().accessClientId, '')
    assert.equal(fields().accessSecretConfigured, false)
    assert.equal(fields().accessReady, false)
    assert.equal(device().codePlaceholder, '')
    assert.equal(app.settingsRegistration.dirty.value, false)
    assert.equal(app.settingsRegistration.valid.value, true)
    const settings = app.settingsRegistration.collect()
    assert.equal(settings.cloudflare_access_enabled, false)
    assert.equal(settings.cloudflare_access_client_secret, undefined)
    assert.equal(settings.cloudflare_access_client_id, undefined)
    assert.equal(settings.enrollment_code, undefined)
    device()['onUpdate:enrollmentCode']('new-code')
    assert.equal(app.settingsRegistration.collect().enrollment_origin, 'https://cloud.onekvm.org')
  }
})

test('Access is required only when the cloud advertises or challenges for it', async () => {
  const app = mount('zh', {
    endpoint_mode: 'official',
    service_enabled: true,
    cloudflare_access_enabled: false,
    cloudflare_access_client_id: '',
    heartbeat_seconds: 30,
  })
  await app.update({
    connection_state: 'Waiting for OneKVM Cloud sign-in',
    active_endpoint: 'https://cloud.onekvm.org/',
    enrolled: false,
    device_id: '—',
    last_error: 'None',
  })

  const fields = pageComponent(app, 'OneKVMCloudEndpointFields')
  assert.equal(fields.props.accessReady, false)
  assert.equal(fields.props.accessRequired, false)
  assert.equal(app.settingsRegistration.valid.value, true)
  assert.equal(app.settingsRegistration.dirty.value, false)
  assert.equal(pageComponent(app, 'OneKVMCloudDeviceFields').props.disabled, false)
  const closed = fields.type.setup(fields.props, { emit() {} })()
  assert.equal(closed.children.some(node => node?.props.class?.includes('oc-access')), false)

  await app.update({ connection_state: 'Authentication failed', enrolled: false, last_error: 'this cloud requires a Cloudflare Access service identity', error_code: 'access_identity_required' })
  const required = pageComponent(app, 'OneKVMCloudEndpointFields')
  assert.equal(required.props.accessRequired, true)
  assert.equal(app.settingsRegistration.valid.value, false)
  assert.equal(pageComponent(app, 'OneKVMCloudDeviceFields').props.disabled, true)
  const opened = required.type.setup(required.props, { emit() {} })()
  const access = opened.children.find(node => node?.props.class?.includes('oc-access'))
  assert.equal(access.children[1].children[1].props.type, 'password')
  assert.equal(app.problem().title, '此服务已启用 Cloudflare Access')
  required.props['onUpdate:endpointMode']('custom')
  required.props['onUpdate:customEndpoint']('https://custom.test')
  assert.equal(pageComponent(app, 'OneKVMCloudEndpointFields').props.accessRequired, false)
  assert.equal(app.settingsRegistration.valid.value, true)
})


test('a browser challenge never requests Access credentials and endpoint changes discard drafts', async () => {
  const app = mount('en', { endpoint_mode: 'official', service_enabled: true })
  const official = { active_endpoint: 'https://cloud.onekvm.org/', enrolled: false, device_access: 'none' }
  await app.update({ ...official, last_error: 'browser challenge', error_code: 'browser_challenge' })
  const endpoint = () => pageComponent(app, 'OneKVMCloudEndpointFields').props
  const device = () => pageComponent(app, 'OneKVMCloudDeviceFields').props
  assert.equal(endpoint().accessRequired, false)
  assert.equal(app.problem().title, 'This service requires a browser check')
  assert.equal(app.settingsRegistration.collect().cloudflare_access_enabled, false)
  await app.update({ ...official, device_access: 'cloudflare-access' })
  assert.equal(endpoint().accessRequired, true)
  endpoint()['onUpdate:accessClientId']('fixture-client-temp')
  endpoint()['onUpdate:accessClientSecret']('fixture-secret-temp')
  device()['onUpdate:enrollmentCode']('code')
  assert.equal(app.settingsRegistration.collect().cloudflare_access_origin, 'https://cloud.onekvm.org')
  endpoint()['onUpdate:endpointMode']('custom')
  endpoint()['onUpdate:customEndpoint']('https://other.example.test')
  assert.equal(device().enrollmentCode, '')
  assert.equal(endpoint().accessClientId, '')
  assert.equal(app.settingsRegistration.collect().cloudflare_access_client_secret, undefined)
  device()['onUpdate:enrollmentCode']('custom-code')
  assert.equal(app.settingsRegistration.collect().enrollment_origin, 'https://other.example.test')
})

test('negotiated cloud capabilities are not shown in the device page', async () => {
  const app = mount('zh')
  await app.update({ connection_state: 'Online', enrolled: true, last_error: 'None', capabilities: ['device-ui', 'device-login-confirm', 'future-capability'] })
  assert.equal(pageComponent(app, 'OneKVMCloudCapabilities'), undefined)

  const actions = pageComponent(app, 'OneKVMCloudConnectedActions')
  const rendered = actions.type.setup(actions.props, { emit() {} })()
  const changeButton = rendered.children[1].children[1]
  assert.equal(changeButton.children.default(), '更换云服务')
})

function viewingPanels(app) {
  return app.render().children.filter((node) => node && node.props && node.props.class === 'oc-panel oc-viewing')
}

function panelTitle(article) {
  const first = article.children[0].children[0]
  const heading = first.type === 'h2' ? first : first.children[0]
  return heading.children
}

function panelSwitch(article, row) {
  const permissions = article.children.filter((node) => node && node.props && node.props.class === 'oc-permission')
  return permissions[row].children[1]
}

test('zero trust is its own panel and hides unavailable settings', () => {
  const app = mount('en', {
    endpoint_mode: 'official',
    service_enabled: true,
    heartbeat_seconds: 30,
    zero_trust: false,
    allow_screenshot: true,
    allow_readonly_stream: true,
    allow_mcp: true,
  })
  let settings = app.settingsRegistration.collect()
  assert.equal(settings.zero_trust, false)
  assert.equal(settings.allow_screenshot, true)
  assert.equal(settings.allow_readonly_stream, true)
  assert.equal(settings.allow_mcp, true)

  let panels = viewingPanels(app)
  const titles = () => panels.map((article) => String(panelTitle(article))).join('|')
  assert.equal(titles(), 'Zero trust|Remote viewing|MCP')
  const help = panels[0].children[0].children[0].children[1].children
  assert.match(help, /Remote view and MCP are unavailable/)
  assert.equal(panelSwitch(panels[0], 0).props.value, false)
  assert.equal(panelSwitch(panels[1], 0).props.value, true)
  assert.equal(panelSwitch(panels[1], 1).props.value, true)
  assert.equal(panelSwitch(panels[2], 0).props.value, true)
  panelSwitch(panels[1], 0).props['onUpdate:value'](false)
  assert.equal(app.settingsRegistration.collect().allow_screenshot, false)
  panelSwitch(panels[1], 0).props['onUpdate:value'](true)

  panelSwitch(panels[0], 0).props['onUpdate:value'](true)
  settings = app.settingsRegistration.collect()
  assert.equal(settings.zero_trust, true)
  assert.equal(settings.allow_screenshot, false)
  assert.equal(settings.allow_readonly_stream, false)
  assert.equal(settings.allow_mcp, false)
  panels = viewingPanels(app)
  assert.equal(titles(), 'Zero trust')
  assert.equal(panelSwitch(panels[0], 0).props.value, true)

  panelSwitch(panels[0], 0).props['onUpdate:value'](false)
  settings = app.settingsRegistration.collect()
  assert.equal(settings.zero_trust, false)
  assert.equal(settings.allow_screenshot, true)
  assert.equal(settings.allow_readonly_stream, true)
  assert.equal(settings.allow_mcp, true)
  panels = viewingPanels(app)
  assert.equal(titles(), 'Zero trust|Remote viewing|MCP')
  assert.equal(panelSwitch(panels[1], 0).props.value, true)
  assert.equal(panelSwitch(panels[1], 1).props.value, true)
  assert.equal(panelSwitch(panels[2], 0).props.value, true)
})

test('manual binding is available in both modes and only browser approval waits for a clean form', async () => {
  for (const mode of ['official', 'custom']) {
    const app = mount('en', { endpoint_mode: mode, custom_endpoint: 'https://Lab.example:8443/' })
    await app.update({ enrolled: false })
    const fields = () => pageComponent(app, 'OneKVMCloudDeviceFields')
    const { type, props } = fields()
    const view = type.setup(props, { emit() {} })()
    const inputs = view.children.find(child => child?.props.class === 'oc-fields').children.filter(Boolean)
    assert.equal(inputs.length, mode === 'official' ? 1 : 2)
    assert.equal(inputs.at(-1).children[1].props.type, 'password')
    assert.equal(view.children[0]?.props.class === 'oc-actions', mode === 'official')
    assert.equal(props.oauthDisabled, false)
    assert.equal('enrollment_code' in app.settingsRegistration.collect(), false)
    props['onUpdate:enrollmentCode'](' t')
    assert.equal(app.settingsRegistration.dirty.value, true)
    assert.equal(fields().props.disabled, false)
    assert.equal(fields().props.oauthDisabled, true)
    fields().props['onUpdate:enrollmentCode'](' test ')
    const result = app.settingsRegistration.collect()
    assert.equal(result.enrollment_code, 'test')
    assert.equal(result.enrollment_origin, mode === 'official' ? 'https://cloud.onekvm.org' : 'https://lab.example:8443')
    app.settingsRegistration.reset(result)
    assert.equal(fields().props.enrollmentCode, '')
    assert.equal(app.settingsRegistration.dirty.value, false)
    assert.equal('enrollment_code' in app.settingsRegistration.collect(), false)
  }
})

test('changing the target clears a saved code and discards drafts across origins', async () => {
  const app = mount('zh', { endpoint_mode: 'custom', custom_endpoint: 'https://one.example' }, ['/enrollment_code'])
  await app.update({ enrolled: false })
  const fields = () => pageComponent(app, 'OneKVMCloudDeviceFields').props
  const endpoint = () => pageComponent(app, 'OneKVMCloudEndpointFields').props
  assert.ok(fields().codePlaceholder)
  assert.equal('enrollment_code' in app.settingsRegistration.collect(), false)
  fields()['onUpdate:enrollmentCode']('draft')
  endpoint()['onUpdate:customEndpoint']('https://two.example')
  assert.equal(fields().enrollmentCode, '')
  assert.equal(fields().codePlaceholder, '')
  assert.equal(app.settingsRegistration.collect().enrollment_code, '')
  fields()['onUpdate:enrollmentCode']('replacement')
  assert.equal(app.settingsRegistration.collect().enrollment_origin, 'https://two.example')
  endpoint()['onUpdate:endpointMode']('official')
  assert.equal(fields().enrollmentCode, '')
  assert.equal(app.settingsRegistration.collect().enrollment_origin, '')
  assert.equal(app.settingsRegistration.collect().enrollment_code, '')
})
