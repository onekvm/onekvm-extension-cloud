(() => {
  const runtime = window.OneKVMPluginUI.v1
  const { computed, defineComponent, h, onBeforeUnmount, onMounted, shallowRef } = runtime.vue
  const { NAlert, NButton, NInput, NInputNumber, NSelect, NSpin, NSwitch, NTag } = runtime.naive
  const labels = runtime.i18n.createMessages({
    'zh-TW': {
      status: '連線狀態', refresh: '重新整理', enrolled: '已註冊', notEnrolled: '尚未註冊',
      deviceId: '裝置 ID', endpoint: '目前端點', instance: '雲端執行個體', lastHeartbeat: '最後心跳', never: '從未',
      stateOnline: '已連線', stateConnecting: '正在連線', stateDisconnected: '已中斷', stateStarting: '正在啟動', stateOffline: '暫時離線', stateAuth: '裝置授權失效',
      stateWaiting: '等待綁定碼', stateSignIn: '等待綁定裝置', stateEnrolling: '正在註冊', stateConfig: '設定錯誤', stateNotStarted: '未啟動',
      endpointSettings: 'Cloud 端點', enabled: '啟用 OneKVM Cloud', endpointMode: '端點模式', official: 'OneKVM 官方', custom: '自訂',
      customEndpoint: '自訂 HTTPS 端點', httpsOnly: '必須是沒有路徑、查詢參數或登入資訊的 HTTPS origin。',
      deviceSettings: '手動綁定', deviceHint: '在 OneKVM Cloud 的「新增裝置」中選擇「手動綁定」。產生綁定碼後，貼到這裡並儲存設定。',
      heartbeat: '心跳間隔（秒）', enrollmentCode: '裝置綁定碼',
      oauth: '使用 OneKVM Cloud 帳號認領', oauthWorking: '正在前往 OneKVM Cloud…',
      configured: '已設定', openCloud: '開啟 OneKVM Cloud', save: '儲存設定',
      connectedTitle: '裝置已註冊', connectedHint: '此裝置已註冊到目前的 Cloud 服務。需要遷移到其他服務時，再更改連線設定。',
      changeService: '更換雲端服務', changeTitle: '更改連線設定', changeHint: '選擇新的端點並完成該服務的裝置註冊。儲存前不會影響目前連線。', cancelChange: '取消更改',
      checkStatus: '檢查連線狀態', diagnostics: '診斷詳情', retrying: '裝置會自動重試連線，恢復後此提示會自動消失。',
      timeoutTitle: '雲端連線逾時', timeoutDetail: '雲端未及時回應。請確認裝置能連上網際網路，稍後再查看狀態。',
      networkTitle: '暫時無法連上雲端', networkDetail: '無法建立連線。請檢查裝置網路；若網路正常，雲端服務可能暫時無法存取。',
      dnsTitle: '找不到雲端服務位址', dnsDetail: '請檢查裝置的網路與 DNS 設定。使用自訂服務時，也請確認網址拼寫正確。',
      tlsTitle: '無法安全連上雲端', tlsDetail: '安全憑證驗證失敗。請檢查裝置日期與時間；使用自架服務時，請確認伺服器憑證有效。',
      serviceTitle: '雲端服務暫時無法使用', serviceDetail: '雲端目前無法處理請求。請稍後再查看狀態；若持續發生，請聯絡服務管理員。',
      authTitle: '裝置授權未通過', authDetail: '請開啟雲端檢查此裝置的綁定狀態。若授權已撤銷，需重新綁定裝置。',
      enrollmentTitle: '綁定碼無效或已過期', enrollmentDetail: '請在雲端取得新的裝置綁定碼，貼回此頁後儲存。',
      uncertainTitle: '無法確認綁定結果', uncertainDetail: '請先查看 OneKVM Cloud 的裝置清單。若未列出這台裝置，請取得新的綁定碼再試一次。',
      rateTitle: '請求過於頻繁', rateDetail: '雲端暫時限制了請求。請稍候，避免重複儲存設定或開始認領。',
      endpointTitle: '雲端網址格式不正確', endpointDetail: '請填入完整的 HTTPS 網址，例如 https://cloud.example.com，不要包含路徑或查詢參數。',
      accessRequiredTitle: '此服務已啟用 Cloudflare Access', accessRequiredDetail: '請向服務管理員確認裝置連線方式。自訂端點不會使用官方服務的憑證。',
      accessTitle: 'Cloudflare Access 憑證不完整', accessDetail: '請一併填寫 Client ID 和 Client Secret。',
      challengeTitle: '此服務要求瀏覽器驗證', challengeDetail: '裝置無法完成網頁驗證。請聯絡服務管理員檢查裝置連線規則。',
      accessAuthTitle: 'Cloudflare Access 拒絕了連線', accessAuthDetail: '請確認 Service Token 尚未過期，且 Access 原則允許它。',
      compatibilityTitle: '此端點與 OneKVM Cloud 不相容', compatibilityDetail: '請確認網址指向相容的 OneKVM Cloud 服務，並檢查服務版本。',
      responseTitle: '雲端回傳的資料無法使用', responseDetail: '請稍後再查看狀態。若持續發生，請將診斷詳情提供給服務管理員。',
      unknownTitle: '雲端連線遇到問題', unknownDetail: '請檢查網路後再查看狀態。若持續發生，可展開診斷詳情協助排查。',
      statusTitle: '暫時無法取得連線狀態', statusDetail: '請重新整理狀態。若持續失敗，請確認 OneKVM Cloud 外掛正在執行。',
      oauthTitle: '未能開始雲端登入', oauthDetail: '請檢查連線狀態後，再次使用 OneKVM Cloud 帳號認領。',
      saveTitle: '設定未能儲存', saveDetail: '請檢查設定後再試一次。',
      viewingTitle: '遠端畫面', zeroTrust: '零信任', zeroTrustHelp: '開啟後，遠端畫面和 MCP 不可用。', allowScreenshot: '允許雲端截圖', allowScreenshotHelp: '雲端可以主動向此裝置要一張畫面。關閉後，雲端看不到截圖。',
      allowReadonlyStream: '允許雲端唯讀畫面', allowReadonlyStreamHelp: '瀏覽器和此裝置用 WebRTC 直接傳 H.264，影片不經過雲端。這不包含鍵盤、滑鼠，也不會登入裝置。',
      mcpTitle: 'MCP', allowMcp: '允許雲端使用 MCP 外掛', allowMcpHelp: '開啟後，雲端帳號可以呼叫此裝置上的 MCP 外掛。外掛自己的存取權杖仍保護直接連線。',
      mcpMissing: '尚未安裝 MCP 外掛。', mcpDisabled: 'MCP 外掛已安裝，但尚未啟用。', mcpInstall: '安裝 MCP 外掛', mcpEnable: '啟用 MCP 外掛',
      mcpInstallFailed: 'MCP 外掛未能安裝。請確認套件來源可用後再試一次。', mcpEnableFailed: 'MCP 外掛未能啟用。',
    },
    zh: {
      status: '连接状态', refresh: '刷新', enrolled: '已注册', notEnrolled: '尚未注册',
      deviceId: '设备 ID', endpoint: '当前端点', instance: '云实例', lastHeartbeat: '最后心跳', never: '从未',
      stateOnline: '在线', stateConnecting: '正在连接', stateDisconnected: '已断开', stateStarting: '正在启动', stateOffline: '暂时离线', stateAuth: '设备授权失效',
      stateWaiting: '等待绑定码', stateSignIn: '等待绑定设备', stateEnrolling: '正在注册', stateConfig: '配置错误', stateNotStarted: '未启动',
      endpointSettings: 'Cloud 端点', enabled: '启用 OneKVM Cloud', endpointMode: '端点模式', official: 'OneKVM 官方', custom: '自定义',
      customEndpoint: '自定义 HTTPS 端点', httpsOnly: '必须是没有路径、查询参数或登录信息的 HTTPS origin。',
      deviceSettings: '手动绑定', deviceHint: '在 OneKVM Cloud 的「添加设备」中选择「手动绑定」。生成绑定码后，粘贴到这里并保存设置。',
      heartbeat: '心跳间隔（秒）', enrollmentCode: '设备绑定码',
      oauth: '使用 OneKVM Cloud 账号认领', oauthWorking: '正在前往 OneKVM Cloud…',
      configured: '已配置', openCloud: '打开 OneKVM Cloud', save: '保存设置',
      connectedTitle: '设备已注册', connectedHint: '此设备已注册到当前 Cloud 服务。需要迁移到其他服务时，再更改连接设置。',
      changeService: '更换云服务', changeTitle: '更改连接设置', changeHint: '选择新的端点并完成该服务的设备注册。保存前不会影响当前连接。', cancelChange: '取消更改',
      checkStatus: '检查连接状态', diagnostics: '诊断详情', retrying: '设备会自动重试连接，恢复后此提示会自动消失。',
      timeoutTitle: '云端连接超时', timeoutDetail: '云端未及时响应。请确认设备能连接互联网，稍后再查看状态。',
      networkTitle: '暂时无法连接云端', networkDetail: '无法建立连接。请检查设备网络；若网络正常，云端服务可能暂时无法访问。',
      dnsTitle: '找不到云服务地址', dnsDetail: '请检查设备的网络和 DNS 设置。使用自定义服务时，也请确认网址拼写正确。',
      tlsTitle: '无法安全连接云端', tlsDetail: '安全证书验证失败。请检查设备日期和时间；使用自托管服务时，请确认服务器证书有效。',
      serviceTitle: '云服务暂时不可用', serviceDetail: '云端目前无法处理请求。请稍后再查看状态；若持续发生，请联系服务管理员。',
      authTitle: '设备授权未通过', authDetail: '请打开云端检查此设备的绑定状态。若授权已撤销，需要重新绑定设备。',
      enrollmentTitle: '绑定码无效或已过期', enrollmentDetail: '请在云端获取新的设备绑定码，粘贴到此页后保存。',
      uncertainTitle: '无法确认绑定结果', uncertainDetail: '请先查看 OneKVM Cloud 的设备列表。若未找到这台设备，请获取新的绑定码重试。',
      rateTitle: '请求过于频繁', rateDetail: '云端暂时限制了请求。请稍候，避免重复保存设置或开始认领。',
      endpointTitle: '云服务网址格式不正确', endpointDetail: '请填写完整的 HTTPS 网址，例如 https://cloud.example.com，不要包含路径或查询参数。',
      accessRequiredTitle: '此服务已启用 Cloudflare Access', accessRequiredDetail: '请向服务管理员确认设备连接方式。自定义端点不会使用官方服务的凭据。',
      accessTitle: 'Cloudflare Access 凭据不完整', accessDetail: '请同时填写 Client ID 和 Client Secret。',
      challengeTitle: '此服务要求浏览器验证', challengeDetail: '设备无法完成网页验证。请联系服务管理员检查设备连接规则。',
      accessAuthTitle: 'Cloudflare Access 拒绝了连接', accessAuthDetail: '请确认 Service Token 未过期，且 Access 策略允许它。',
      compatibilityTitle: '此端点与 OneKVM Cloud 不兼容', compatibilityDetail: '请确认网址指向兼容的 OneKVM Cloud 服务，并检查服务版本。',
      responseTitle: '云端返回的数据无法使用', responseDetail: '请稍后再查看状态。若持续发生，请将诊断详情提供给服务管理员。',
      unknownTitle: '云端连接遇到问题', unknownDetail: '请检查网络后再查看状态。若持续发生，可展开诊断详情协助排查。',
      statusTitle: '暂时无法获取连接状态', statusDetail: '请刷新状态。若持续失败，请确认 OneKVM Cloud 插件正在运行。',
      oauthTitle: '未能开始云端登录', oauthDetail: '请检查连接状态后，再次使用 OneKVM Cloud 账号认领。',
      saveTitle: '设置未能保存', saveDetail: '请检查设置后再试一次。',
      viewingTitle: '远程画面', zeroTrust: '零信任', zeroTrustHelp: '开启后，远程画面和 MCP 不可用。', allowScreenshot: '允许云端截图', allowScreenshotHelp: '云端可以主动向此设备要一张画面。关闭后，云端看不到截图。',
      allowReadonlyStream: '允许云端只读画面', allowReadonlyStreamHelp: '浏览器和此设备用 WebRTC 直接传 H.264，视频不经过云端。这不包含键盘、鼠标，也不会登录设备。',
      mcpTitle: 'MCP', allowMcp: '允许云端使用 MCP 插件', allowMcpHelp: '开启后，云端账号可以调用此设备上的 MCP 插件。插件自己的访问令牌仍保护直接连接。',
      mcpMissing: '尚未安装 MCP 插件。', mcpDisabled: 'MCP 插件已安装，但尚未启用。', mcpInstall: '安装 MCP 插件', mcpEnable: '启用 MCP 插件',
      mcpInstallFailed: 'MCP 插件未能安装。请确认软件源可用后再试一次。', mcpEnableFailed: 'MCP 插件未能启用。',
    },
    en: {
      status: 'Connection status', refresh: 'Refresh', enrolled: 'Enrolled', notEnrolled: 'Not enrolled',
      deviceId: 'Device ID', endpoint: 'Active endpoint', instance: 'Cloud instance', lastHeartbeat: 'Last heartbeat', never: 'Never',
      stateOnline: 'Online', stateConnecting: 'Connecting', stateDisconnected: 'Disconnected', stateStarting: 'Starting', stateOffline: 'Temporarily offline', stateAuth: 'Device authorization expired',
      stateWaiting: 'Waiting for binding code', stateSignIn: 'Waiting for device binding', stateEnrolling: 'Enrolling', stateConfig: 'Configuration error', stateNotStarted: 'Not started',
      endpointSettings: 'Cloud endpoint', enabled: 'Enable OneKVM Cloud', endpointMode: 'Endpoint mode', official: 'OneKVM official', custom: 'Custom',
      customEndpoint: 'Custom HTTPS endpoint', httpsOnly: 'Use an HTTPS origin without a path, query, or embedded credentials.',
      deviceSettings: 'Manual binding', deviceHint: 'In OneKVM Cloud, choose Add device → Manual binding. Generate a code, paste it here and save the settings.',
      heartbeat: 'Heartbeat interval (seconds)', enrollmentCode: 'Binding code',
      oauth: 'Connect with OneKVM Cloud', oauthWorking: 'Opening OneKVM Cloud…',
      configured: 'Configured', openCloud: 'Open OneKVM Cloud', save: 'Save settings',
      connectedTitle: 'Device enrolled', connectedHint: 'This device is enrolled with the current cloud service. Change the connection only when moving it to another service.',
      changeService: 'Change cloud service', changeTitle: 'Change connection', changeHint: 'Choose the new endpoint and enroll the device with that service. Nothing changes until you save.', cancelChange: 'Cancel changes',
      checkStatus: 'Check connection status', diagnostics: 'Diagnostic details', retrying: 'The device retries automatically. This notice will clear when the connection recovers.',
      timeoutTitle: 'Cloud connection timed out', timeoutDetail: 'The cloud did not respond in time. Check that the device has internet access, then check its status again shortly.',
      networkTitle: 'Unable to reach the cloud', networkDetail: 'A connection could not be established. Check the device network. If it is working, the cloud may be temporarily unreachable.',
      dnsTitle: 'Cloud address could not be found', dnsDetail: 'Check the device network and DNS settings. For a custom service, also check the spelling of its address.',
      tlsTitle: 'Unable to connect securely', tlsDetail: 'Certificate verification failed. Check the device date and time. For a self-hosted service, make sure its certificate is valid.',
      serviceTitle: 'Cloud service temporarily unavailable', serviceDetail: 'The cloud cannot process this request right now. Check again shortly. If the problem persists, contact the service administrator.',
      authTitle: 'Device authorization was rejected', authDetail: 'Open the cloud to check this device\'s enrollment. If its authorization was revoked, enroll the device again.',
      enrollmentTitle: 'Binding code is invalid or expired', enrollmentDetail: 'Get a new binding code from the cloud, paste it here, and save the settings.',
      uncertainTitle: 'Could not confirm device enrollment', uncertainDetail: 'Check the device list in OneKVM Cloud. If this device is missing, get a new binding code and try again.',
      rateTitle: 'Too many requests', rateDetail: 'The cloud is temporarily limiting requests. Wait a little before saving settings or starting enrollment again.',
      endpointTitle: 'Cloud address is invalid', endpointDetail: 'Enter a complete HTTPS address, such as https://cloud.example.com, without a path or query parameters.',
      accessRequiredTitle: 'This service uses Cloudflare Access', accessRequiredDetail: 'Ask the service administrator how to connect this device. Custom endpoints never receive credentials for the official service.',
      accessTitle: 'Incomplete Cloudflare Access credentials', accessDetail: 'Enter both the Client ID and Client Secret.',
      challengeTitle: 'This service requires a browser check', challengeDetail: 'The device cannot complete a browser check. Ask the service administrator to review the device connection rules.',
      accessAuthTitle: 'Cloudflare Access rejected the connection', accessAuthDetail: 'Check that the Service Token is unexpired and allowed by the Access policy.',
      compatibilityTitle: 'This endpoint is not compatible with OneKVM Cloud', compatibilityDetail: 'Check that the address points to a compatible OneKVM Cloud service and check its version.',
      responseTitle: 'Cloud response could not be used', responseDetail: 'Check the status again shortly. If this continues, share the diagnostic details with the service administrator.',
      unknownTitle: 'Cloud connection encountered a problem', unknownDetail: 'Check the network, then check the status again. If this continues, expand the diagnostic details to help investigate.',
      statusTitle: 'Unable to read connection status', statusDetail: 'Refresh the status. If this continues, check that the OneKVM Cloud plugin is running.',
      oauthTitle: 'Cloud sign-in could not start', oauthDetail: 'Check the connection status, then try enrolling with your OneKVM Cloud account again.',
      saveTitle: 'Settings could not be saved', saveDetail: 'Check the settings, then try again.',
      viewingTitle: 'Remote viewing', zeroTrust: 'Zero trust', zeroTrustHelp: 'Remote view and MCP are unavailable while this is on.', allowScreenshot: 'Allow cloud screenshots', allowScreenshotHelp: 'The cloud may ask this device for one still image. While this is off, the cloud cannot see a screenshot.',
      allowReadonlyStream: 'Allow a read-only cloud view', allowReadonlyStreamHelp: 'The browser and this device exchange H.264 directly over WebRTC. The video does not pass through the cloud. This does not include keyboard, mouse, or a device login.',
      mcpTitle: 'MCP', allowMcp: 'Allow cloud access to the MCP plugin', allowMcpHelp: 'When this is on, the cloud account can call the MCP plugin on this device. The plugin token still protects a direct connection.',
      mcpMissing: 'The MCP plugin is not installed.', mcpDisabled: 'The MCP plugin is installed but not enabled.', mcpInstall: 'Install MCP plugin', mcpEnable: 'Enable MCP plugin',
      mcpInstallFailed: 'The MCP plugin could not be installed. Check the package feed and try again.', mcpEnableFailed: 'The MCP plugin could not be enabled.',
    },
  })

  const OFFICIAL_ENDPOINT = 'https://cloud.onekvm.org'
  function officialClientId(settings) {
    return settings.cloudflare_access_origin === OFFICIAL_ENDPOINT ? String(settings.cloudflare_access_client_id || '') : ''
  }
  const EMPTY_STATUS = {
    connection_state: 'Not started',
    active_endpoint: '—',
    instance_name: '—',
    enrolled: null,
    device_id: '—',
    last_heartbeat: 'Never',
    last_error: 'None',
    error_code: '',
  }

  function stateLabel(state) {
    const known = {
      Online: labels.stateOnline,
      Connecting: labels.stateConnecting,
      Disconnected: labels.stateDisconnected,
      Offline: labels.stateOffline,
      'Authentication failed': labels.stateAuth,
      Starting: labels.stateStarting,
      'Waiting for enrollment code': labels.stateWaiting,
      'Waiting for OneKVM Cloud sign-in': labels.stateSignIn,
      Enrolling: labels.stateEnrolling,
      'Configuration error': labels.stateConfig,
      'Not started': labels.stateNotStarted,
    }
    return known[state] || state || labels.stateNotStarted
  }

  function stateType(state) {
    if (state === 'Online') return 'success'
    if (state === 'Connecting' || state === 'Starting' || state === 'Enrolling') return 'info'
    if (state === 'Waiting for enrollment code' || state === 'Waiting for OneKVM Cloud sign-in') return 'warning'
    if (state === 'Offline') return 'warning'
    if (state === 'Configuration error' || state === 'Disconnected' || state === 'Authentication failed') return 'error'
    return 'default'
  }

  function connectionProblem(reason, code = '', fallback = 'request_failed') {
    const raw = String(reason instanceof Error ? reason.message : reason || '').trim()
    if (!raw || raw === 'None') return null
    // Older installed workers report only text; prefer the structured code when available.
    if (!code) {
      if (/invalid[_ ]enrollment|enroll(?:ment)? code.*(?:invalid|expired)/i.test(raw)) code = 'invalid_enrollment_code'
      else if (/HTTP 5\d\d/i.test(raw)) code = 'service_unavailable'
      else if (/HTTP 429|rate_limited/i.test(raw)) code = 'rate_limited'
      else if (/HTTP (401|403)|Authentication failed/i.test(raw)) code = 'authentication_failed'
      else if (/certificate|\bTLS\b/i.test(raw)) code = 'tls_error'
      else if (/\bDNS\b|failed to lookup|name or service not known/i.test(raw)) code = 'dns_error'
      else if (/timed? ?out|timeout/i.test(raw)) code = 'network_timeout'
      else if (/connection refused|network.*unreachable|error sending request/i.test(raw)) code = 'network_unreachable'
      else if (/invalid endpoint|HTTPS is required/i.test(raw)) code = 'invalid_endpoint'
      else if (/invalid discovery|does not advertise|HTTP 404/i.test(raw)) code = 'incompatible_service'
      else if (/invalid JSON|response exceeds|invalid.*authorization URL|runtime status is invalid/i.test(raw)) code = 'invalid_response'
      else code = fallback
    }
    const kinds = {
      browser_challenge: 'challenge',
      network_timeout: 'timeout', network_unreachable: 'network', dns_error: 'dns', tls_error: 'tls',
      service_unavailable: 'service', authentication_failed: 'auth', invalid_enrollment_code: 'enrollment',
      enrollment_uncertain: 'uncertain',
      rate_limited: 'rate', invalid_endpoint: 'endpoint', invalid_access_credentials: 'access', access_identity_required: 'accessRequired', access_authentication_failed: 'accessAuth', incompatible_service: 'compatibility',
      invalid_response: 'response', status_unavailable: 'status', oauth_failed: 'oauth', save_failed: 'save',
    }
    const kind = kinds[code] || 'unknown'
    const retrying = ['timeout', 'network', 'dns', 'service', 'rate', 'unknown'].includes(kind) && fallback === 'request_failed'
    return { title: labels[`${kind}Title`], detail: labels[`${kind}Detail`], type: retrying ? 'warning' : 'error', retrying, raw, code }
  }

  const ConnectionProblem = defineComponent({
    name: 'OneKVMCloudConnectionProblem',
    props: {
      problem: { type: Object, required: true },
      loading: { type: Boolean, default: false },
    },
    emits: ['refresh'],
    setup(props, { emit }) {
      return () => h(NAlert, { type: props.problem.type, title: props.problem.title, showIcon: false, role: 'alert', class: 'oc-problem' }, {
        default: () => [
          h('p', { class: 'oc-problem-copy' }, props.problem.detail),
          props.problem.retrying ? h('p', { class: 'oc-problem-copy' }, labels.retrying) : null,
          h('div', { class: 'oc-problem-actions' }, [
            h(NButton, { secondary: true, size: 'small', loading: props.loading, onClick: () => emit('refresh') }, { default: () => labels.checkStatus }),
          ]),
          h('details', { class: 'oc-diagnostics' }, [
            h('summary', labels.diagnostics),
            h('pre', props.problem.raw),
          ]),
        ],
      })
    },
  })

  function enrolled(status) {
    if (status && typeof status.enrolled === 'boolean') return status.enrolled
    const id = status && status.device_id
    return typeof id === 'string' && id !== '' && id !== '—' && id !== '-'
  }

  function origin(raw) {
    try {
      return new URL(String(raw || '').trim()).origin
    } catch (_) {
      return ''
    }
  }

  function enrolledForConfiguration(status, mode, customEndpoint) {
    if (!enrolled(status)) return false
    const expected = mode === 'custom' ? origin(customEndpoint) : OFFICIAL_ENDPOINT
    const active = origin(status && status.active_endpoint)
    return Boolean(expected) && (!active || active === expected)
  }

  function validOrigin(raw) {
    try {
      const parsed = new URL(raw)
      return parsed.protocol === 'https:' && parsed.username === '' && parsed.password === '' && (parsed.pathname === '/' || parsed.pathname === '') && parsed.search === '' && parsed.hash === ''
    } catch (_) {
      return false
    }
  }

  function appHref(mode, customEndpoint, status) {
    if (!enrolled(status)) return ''
    const advertised = status.web_app_url
    const expected = mode === 'custom' ? origin(customEndpoint) : OFFICIAL_ENDPOINT
    if (advertised) {
      try {
        const app = new URL(advertised)
        if (app.protocol === 'https:' && app.origin === expected && !app.username && !app.password && !app.search && !app.hash) return app.toString()
      } catch (_) {}
    }
    if (mode !== 'custom') return `${expected}/app`
    const raw = status.active_endpoint && status.active_endpoint !== '—' ? status.active_endpoint : customEndpoint
    if (!validOrigin(String(raw || '').trim())) return ''
    return `${new URL(String(raw).trim()).origin}/app`
  }

  function formatTime(value) {
    if (!value || value === 'Never' || value === '—') return labels.never
    const date = new Date(value)
    return Number.isNaN(date.getTime()) ? value : date.toLocaleString()
  }

  const ConnectionStatus = defineComponent({
    name: 'OneKVMCloudConnectionStatus',
    props: {
      status: { type: Object, required: true },
      ready: { type: Boolean, default: false },
      loading: { type: Boolean, default: false },
    },
    emits: ['refresh'],
    setup(props, { emit }) {
      const row = (label, value, code = false) => h('div', { class: 'oc-status-value' }, [
        h('span', { class: 'oc-label' }, label),
        h(code ? 'code' : 'span', { class: code ? 'oc-code' : 'oc-value' }, value || '—'),
      ])
      return () => {
        const status = props.status
        const isEnrolled = enrolled(status)
        return h('article', { class: 'oc-panel oc-status-panel' }, [
          h('div', { class: 'oc-panel-heading' }, [
            h('div', { class: 'oc-status-title' }, [
              h('strong', labels.status),
              h('div', { class: 'oc-tags' }, [
                h(NTag, { type: stateType(status.connection_state), bordered: false, size: 'small' }, { default: () => stateLabel(status.connection_state) }),
                props.ready ? h(NTag, { type: isEnrolled ? 'info' : 'warning', bordered: false, size: 'small' }, { default: () => isEnrolled ? labels.enrolled : labels.notEnrolled }) : null,
              ]),
            ]),
            h(NButton, { secondary: true, size: 'small', loading: props.loading, onClick: () => emit('refresh') }, { default: () => labels.refresh }),
          ]),
          h('div', { class: 'oc-status-grid' }, [
            row(labels.deviceId, status.device_id, true),
            row(labels.endpoint, status.connected_via || status.active_endpoint, true),
            row(labels.instance, status.instance_name),
            row(labels.lastHeartbeat, formatTime(status.last_heartbeat)),
          ]),
        ])
      }
    },
  })

  const ConnectedActions = defineComponent({
    name: 'OneKVMCloudConnectedActions',
    props: {
      appUrl: { type: String, default: '' },
      disabled: { type: Boolean, default: false },
    },
    emits: ['configure'],
    setup(props, { emit }) {
      return () => h('article', { class: 'oc-panel oc-connected-panel' }, [
        h('div', { class: 'oc-device-copy' }, [
          h('strong', labels.connectedTitle),
          h('p', labels.connectedHint),
        ]),
        h('div', { class: 'oc-actions' }, [
          props.appUrl ? h(NButton, { tag: 'a', href: props.appUrl, target: '_blank', rel: 'noopener noreferrer', type: 'primary' }, { default: () => labels.openCloud }) : null,
          h(NButton, { secondary: true, disabled: props.disabled, onClick: () => emit('configure') }, { default: () => labels.changeService }),
        ]),
      ])
    },
  })

  const ConnectionEditorIntro = defineComponent({
    name: 'OneKVMCloudConnectionEditorIntro',
    props: {
      canCancel: { type: Boolean, default: false },
      disabled: { type: Boolean, default: false },
    },
    emits: ['cancel'],
    setup(props, { emit }) {
      return () => h('article', { class: 'oc-panel oc-editor-intro' }, [
        h('div', { class: 'oc-device-copy' }, [
          h('strong', labels.changeTitle),
          h('p', labels.changeHint),
        ]),
        props.canCancel ? h(NButton, { secondary: true, disabled: props.disabled, onClick: () => emit('cancel') }, { default: () => labels.cancelChange }) : null,
      ])
    },
  })

  const EndpointFields = defineComponent({
    name: 'OneKVMCloudEndpointFields',
    props: {
      serviceEnabled: { type: Boolean, required: true },
      endpointMode: { type: String, required: true },
      customEndpoint: { type: String, required: true },
      accessClientId: { type: String, required: true },
      accessClientSecret: { type: String, required: true },
      accessSecretConfigured: { type: Boolean, default: false },
      accessReady: { type: Boolean, default: false },
      accessRequired: { type: Boolean, default: false },
      disabled: { type: Boolean, default: false },
    },
    emits: [
      'update:serviceEnabled', 'update:endpointMode', 'update:customEndpoint',
      'update:accessClientId', 'update:accessClientSecret',
    ],
    setup(props, { emit }) {
      return () => h('article', { class: 'oc-panel' }, [
        h('strong', labels.endpointSettings),
        h('label', { class: 'oc-switch-row' }, [
          h('span', labels.enabled),
          h(NSwitch, { value: props.serviceEnabled, disabled: props.disabled, 'onUpdate:value': (value) => emit('update:serviceEnabled', value) }),
        ]),
        h('div', { class: 'oc-fields' }, [
          h('label', { class: 'oc-field oc-field-wide' }, [
            h('span', labels.endpointMode),
            h(NSelect, {
              value: props.endpointMode,
              options: [
                { label: labels.official, value: 'official' },
                { label: labels.custom, value: 'custom' },
              ],
              disabled: props.disabled,
              'onUpdate:value': (value) => emit('update:endpointMode', value || 'official'),
            }),
          ]),
          props.endpointMode === 'custom' ? h('label', { class: 'oc-field oc-field-wide' }, [
            h('span', labels.customEndpoint),
            h(NInput, {
              value: props.customEndpoint,
              placeholder: 'https://cloud.example.com',
              disabled: props.disabled,
              'onUpdate:value': (value) => emit('update:customEndpoint', value),
            }),
          ]) : null,
        ]),
        props.endpointMode === 'custom' ? h('small', { class: 'oc-help' }, labels.httpsOnly) : null,
        props.endpointMode === 'official' && props.accessRequired ? h('div', { class: 'oc-fields oc-access' }, [
          h('label', { class: 'oc-field' }, [
            h('span', 'Cloudflare Access Client ID'),
            h(NInput, {
              value: props.accessClientId, disabled: props.disabled, maxlength: 256, placeholder: '',
              'onUpdate:value': value => emit('update:accessClientId', value),
            }),
          ]),
          h('label', { class: 'oc-field' }, [
            h('span', 'Cloudflare Access Client Secret'),
            h(NInput, {
              value: props.accessClientSecret, type: 'password', disabled: props.disabled, maxlength: 512,
              inputProps: { autocomplete: 'new-password' },
              placeholder: props.accessSecretConfigured && props.accessReady ? labels.configured : '',
              'onUpdate:value': value => emit('update:accessClientSecret', value),
            }),
          ]),
        ]) : null,
      ])
    },
  })

  const OFFICIAL_HEARTBEAT = 30

  function officialAuthorizeUrl(raw, status) {
    try {
      const url = new URL(raw)
      const app = new URL(status.web_app_url || `${OFFICIAL_ENDPOINT}/app`)
      return app.origin === OFFICIAL_ENDPOINT && url.origin === app.origin && url.pathname === app.pathname && !url.username && !url.password ? url.toString() : ''
    } catch (_) {
      return ''
    }
  }

  const DeviceFields = defineComponent({
    name: 'OneKVMCloudDeviceFields',
    props: {
      official: { type: Boolean, required: true },
      enrolled: { type: Boolean, required: true },
      heartbeat: { type: Number, required: true },
      enrollmentCode: { type: String, required: true },
      codePlaceholder: { type: String, default: '' },
      appUrl: { type: String, default: '' },
      oauthBusy: { type: Boolean, default: false },
      oauthDisabled: { type: Boolean, default: false },
      disabled: { type: Boolean, default: false },
    },
    emits: ['update:heartbeat', 'update:enrollmentCode', 'oauth'],
    setup(props, { emit }) {
      return () => {
        if (props.official && props.enrolled) return null
        return h('article', { class: 'oc-panel' }, [
          props.official ? h('div', { class: 'oc-actions' }, [
            h(NButton, {
              type: 'primary',
              loading: props.oauthBusy,
              disabled: props.disabled || props.oauthDisabled,
              onClick: () => emit('oauth'),
            }, { default: () => labels.oauth }),
          ]) : null,
          h('div', { class: 'oc-device-copy' }, [
            h('strong', labels.deviceSettings),
            h('p', labels.deviceHint),
          ]),
          h('div', { class: 'oc-fields' }, [
            !props.official ? h('label', { class: 'oc-field' }, [
              h('span', labels.heartbeat),
              h(NInputNumber, {
                value: props.heartbeat,
                min: 15,
                max: 300,
                step: 1,
                disabled: props.disabled,
                'onUpdate:value': (value) => emit('update:heartbeat', value),
              }),
            ]) : null,
            h('label', { class: 'oc-field oc-field-wide' }, [
              h('span', labels.enrollmentCode),
              h(NInput, {
                value: props.enrollmentCode,
                type: 'password',
                showPasswordOn: 'click',
                maxlength: 64,
                placeholder: props.codePlaceholder,
                disabled: props.disabled,
                'onUpdate:value': (value) => emit('update:enrollmentCode', value),
              }),
            ]),
          ]),
          props.appUrl ? h('div', { class: 'oc-actions' }, [
            h(NButton, { tag: 'a', href: props.appUrl, target: '_blank', rel: 'noopener noreferrer', secondary: true }, { default: () => labels.openCloud }),
          ]) : null,
        ])
      }
    },
  })

  const Page = defineComponent({
    name: 'OneKVMCloudPage',
    props: { host: { type: Object, required: true } },
    setup(props) {
      const initial = props.host.extension.value.settings || {}
      const serviceEnabled = shallowRef(initial.service_enabled !== false)
      const endpointMode = shallowRef(initial.endpoint_mode === 'custom' ? 'custom' : 'official')
      const customEndpoint = shallowRef(String(initial.custom_endpoint || ''))
      const accessClientId = shallowRef(officialClientId(initial))
      const accessClientSecret = shallowRef('')
      const accessSecretTouched = shallowRef(false)
      const heartbeat = shallowRef(Number(initial.heartbeat_seconds) || 30)
      const zeroTrust = shallowRef(initial.zero_trust === true)
      const allowScreenshot = shallowRef(initial.allow_screenshot === true)
      const allowReadonlyStream = shallowRef(initial.allow_readonly_stream === true)
      const allowMcp = shallowRef(initial.allow_mcp === true)
      const mcpInstalled = shallowRef(false)
      const mcpEnabled = shallowRef(false)
      const mcpKnown = shallowRef(false)
      const enrollmentCode = shallowRef('')
      const enrollmentTouched = shallowRef(false)
      const status = shallowRef({ ...EMPTY_STATUS })
      const statusReady = shallowRef(false)
      const editingConnection = shallowRef(false)
      const loading = shallowRef(false)
      const busy = shallowRef('')
      const error = shallowRef(null)
      const problem = computed(() => error.value || connectionProblem(status.value.last_error, status.value.error_code))
      const saved = shallowRef('')
      let timer = null
      let baseline = {
        serviceEnabled: serviceEnabled.value,
        endpointMode: endpointMode.value,
        customEndpoint: customEndpoint.value,
        accessClientId: accessClientId.value,
        heartbeat: heartbeat.value,
        zeroTrust: zeroTrust.value,
        allowScreenshot: allowScreenshot.value,
        allowReadonlyStream: allowReadonlyStream.value,
        allowMcp: allowMcp.value,
      }

      const selectedOrigin = () => endpointMode.value === 'official' ? OFFICIAL_ENDPOINT : origin(customEndpoint.value)
      const serviceChanged = () => endpointMode.value !== baseline.endpointMode ||
        (endpointMode.value === 'custom' && selectedOrigin() !== origin(baseline.customEndpoint))
      function discardCode() {
        enrollmentCode.value = ''
        enrollmentTouched.value = false
      }
      const effectiveHeartbeat = () => endpointMode.value === 'official' ? OFFICIAL_HEARTBEAT : heartbeat.value
      const snapshot = () => JSON.stringify([
        serviceEnabled.value,
        endpointMode.value,
        customEndpoint.value.trim(),
        endpointMode.value === 'official',
        endpointMode.value === 'official' ? accessClientId.value.trim() : '',
        endpointMode.value === 'official' && accessSecretTouched.value ? accessClientSecret.value : null,
        effectiveHeartbeat(),
        enrollmentTouched.value ? enrollmentCode.value : null,
        zeroTrust.value,
        zeroTrust.value ? false : allowScreenshot.value,
        zeroTrust.value ? false : allowReadonlyStream.value,
        zeroTrust.value ? false : allowMcp.value,
      ])
      saved.value = snapshot()
      const dirty = computed(() => snapshot() !== saved.value)
      const accessSecretConfigured = computed(() => {
        const secrets = props.host.extension.value.secrets_configured || []
        return props.host.extension.value.settings.cloudflare_access_origin === OFFICIAL_ENDPOINT && secrets.includes('/cloudflare_access_client_secret')
      })
      const accessReady = computed(() => {
        const accessId = accessClientId.value.trim()
        const accessIdUnchanged = accessId === baseline.accessClientId.trim()
        const accessSecretOk = accessSecretTouched.value
          ? accessClientSecret.value.trim() !== ''
          : accessSecretConfigured.value && accessIdUnchanged
        return accessId !== '' && accessSecretOk
      })
      const accessRequired = computed(() => endpointMode.value === 'official' && baseline.endpointMode === 'official' &&
        (!origin(status.value.active_endpoint) || origin(status.value.active_endpoint) === OFFICIAL_ENDPOINT) &&
        (status.value.device_access === 'cloudflare-access' || ['access_identity_required', 'access_authentication_failed', 'invalid_access_credentials'].includes(status.value.error_code)))
      const valid = computed(() => {
        const interval = effectiveHeartbeat()
        const endpointOk = endpointMode.value === 'official' || validOrigin(customEndpoint.value.trim())
        const identityEntered = accessClientId.value.trim() !== '' || (accessSecretTouched.value ? accessClientSecret.value.trim() !== '' : accessSecretConfigured.value)
        const accessOk = endpointMode.value !== 'official' || accessReady.value || (!accessRequired.value && !identityEntered)
        return Number.isInteger(interval) && interval >= 15 && interval <= 300 && endpointOk && accessOk
      })
      const currentEnrollment = computed(() => statusReady.value && enrolledForConfiguration(
        status.value,
        endpointMode.value,
        customEndpoint.value,
      ))
      const showEditor = computed(() => statusReady.value && (!currentEnrollment.value || editingConnection.value))
      const codeConfigured = computed(() => {
        const secrets = props.host.extension.value.secrets_configured || []
        const scope = props.host.extension.value.settings.enrollment_origin
        return secrets.includes('/enrollment_code') && !serviceChanged() &&
          (scope ? scope === selectedOrigin() : endpointMode.value === 'custom')
      })

      const unregister = props.host.registerSettings({
        dirty,
        valid,
        showHostActions: false,
        collect: () => {
          const settings = {
            service_enabled: serviceEnabled.value,
            endpoint_mode: endpointMode.value,
            custom_endpoint: customEndpoint.value.trim(),
            cloudflare_access_enabled: endpointMode.value === 'official' && accessReady.value,
            heartbeat_seconds: effectiveHeartbeat(),
            zero_trust: zeroTrust.value,
            allow_screenshot: zeroTrust.value ? false : allowScreenshot.value,
            allow_readonly_stream: zeroTrust.value ? false : allowReadonlyStream.value,
            allow_mcp: zeroTrust.value ? false : allowMcp.value,
          }
          if (accessSecretTouched.value && endpointMode.value === 'official') {
            settings.cloudflare_access_client_id = accessClientId.value.trim()
            settings.cloudflare_access_client_secret = accessClientSecret.value.trim()
            settings.cloudflare_access_origin = settings.cloudflare_access_client_secret ? selectedOrigin() : ''
          }
          // Omit the redacted code on unrelated saves. Never move it to another service.
          if (enrollmentTouched.value || serviceChanged()) {
            settings.enrollment_code = enrollmentCode.value.trim()
            settings.enrollment_origin = settings.enrollment_code ? selectedOrigin() : ''
          }
          return settings
        },
        reset: (settings) => {
          serviceEnabled.value = settings.service_enabled !== false
          endpointMode.value = settings.endpoint_mode === 'custom' ? 'custom' : 'official'
          customEndpoint.value = String(settings.custom_endpoint || '')
          accessClientId.value = officialClientId(settings)
          accessClientSecret.value = ''
          accessSecretTouched.value = false
          heartbeat.value = Number(settings.heartbeat_seconds) || 30
          zeroTrust.value = settings.zero_trust === true
          allowScreenshot.value = settings.allow_screenshot === true
          allowReadonlyStream.value = settings.allow_readonly_stream === true
          allowMcp.value = settings.allow_mcp === true
          discardCode()
          saved.value = snapshot()
          baseline = {
            serviceEnabled: serviceEnabled.value,
            endpointMode: endpointMode.value,
            customEndpoint: customEndpoint.value,
            accessClientId: accessClientId.value,
            heartbeat: heartbeat.value,
            zeroTrust: zeroTrust.value,
            allowScreenshot: allowScreenshot.value,
            allowReadonlyStream: allowReadonlyStream.value,
            allowMcp: allowMcp.value,
          }
        },
      })

      const unwrap = (value) => value && typeof value === 'object' && value.response ? value.response : value

      async function refresh(showSpinner = false) {
        if (loading.value) return
        loading.value = true
        if (showSpinner) {
          busy.value = 'refresh'
          error.value = null
        }
        try {
          const next = unwrap(await props.host.invoke('status'))
          if (!next || typeof next !== 'object') throw new Error('Invalid cloud status response')
          status.value = { ...EMPTY_STATUS, ...next }
          statusReady.value = true
          if (error.value && error.value.code === 'status_unavailable') error.value = null
        } catch (reason) {
          error.value = connectionProblem(reason, 'status_unavailable', 'status_unavailable')
        } finally {
          loading.value = false
          if (busy.value === 'refresh') busy.value = ''
        }
      }

      async function beginOauth() {
        if (endpointMode.value !== 'official' || currentEnrollment.value || !valid.value || dirty.value || busy.value) return
        busy.value = 'oauth'
        error.value = null
        try {
          const result = unwrap(await props.host.invoke('begin_oauth', { origin: window.location.origin }))
          const target = officialAuthorizeUrl(result && result.authorize_url, status.value)
          if (!target) throw new Error('Invalid OneKVM Cloud authorization URL')
          window.location.assign(target)
        } catch (reason) {
          error.value = connectionProblem(reason, '', 'oauth_failed')
          busy.value = ''
        }
      }

      async function saveSettings() {
        if (!valid.value || !dirty.value || busy.value) return
        busy.value = 'save'
        error.value = null
        try {
          const success = await props.host.saveSettings()
          if (success === false) {
            error.value = connectionProblem('Settings were not saved', 'save_failed', 'save_failed')
          } else {
            editingConnection.value = false
            await refresh(true)
          }
        } catch (reason) {
          error.value = connectionProblem(reason, '', 'save_failed')
        } finally {
          busy.value = ''
        }
      }

      function cancelEditing() {
        serviceEnabled.value = baseline.serviceEnabled
        endpointMode.value = baseline.endpointMode
        customEndpoint.value = baseline.customEndpoint
        accessClientId.value = baseline.accessClientId
        accessClientSecret.value = ''
        accessSecretTouched.value = false
        heartbeat.value = baseline.heartbeat
        zeroTrust.value = baseline.zeroTrust
        allowScreenshot.value = baseline.allowScreenshot
        allowReadonlyStream.value = baseline.allowReadonlyStream
        allowMcp.value = baseline.allowMcp
        discardCode()
        editingConnection.value = false
      }

      async function refreshMcp() {
        if (typeof fetch !== 'function') return
        try {
          const response = await fetch('/api/extensions', { headers: { accept: 'application/json' } })
          if (!response.ok) return
          const list = await response.json()
          const found = Array.isArray(list) ? list.find((item) => item && item.id === 'mcp') : null
          mcpInstalled.value = Boolean(found && found.installed)
          mcpEnabled.value = Boolean(found && found.enabled)
          mcpKnown.value = true
        } catch {
          mcpKnown.value = false
        }
      }

      async function installMcp() {
        if (typeof fetch !== 'function' || busy.value) return
        busy.value = 'mcp-install'
        error.value = null
        try {
          const response = await fetch('/api/extensions', {
            method: 'POST',
            headers: { 'content-type': 'application/json', accept: 'application/json' },
            body: JSON.stringify({ id: 'mcp' }),
          })
          if (!response.ok) throw new Error(labels.mcpInstallFailed)
          await refreshMcp()
        } catch (reason) {
          error.value = { title: labels.mcpInstallFailed, detail: labels.mcpMissing, type: 'error', retrying: false, raw: String(reason && reason.message || reason || ''), code: 'mcp_install_failed' }
        } finally {
          busy.value = ''
        }
      }

      async function enableMcp() {
        if (typeof fetch !== 'function' || busy.value) return
        busy.value = 'mcp-enable'
        error.value = null
        try {
          const response = await fetch('/api/extensions/mcp/enable', { method: 'POST', headers: { accept: 'application/json' } })
          if (!response.ok) throw new Error(labels.mcpEnableFailed)
          await refreshMcp()
        } catch (reason) {
          error.value = { title: labels.mcpEnableFailed, detail: labels.mcpDisabled, type: 'error', retrying: false, raw: String(reason && reason.message || reason || ''), code: 'mcp_enable_failed' }
        } finally {
          busy.value = ''
        }
      }

      onMounted(() => {
        void refresh(true)
        void refreshMcp()
        timer = window.setInterval(() => { void refresh(false) }, 5000)
      })
      onBeforeUnmount(() => {
        unregister()
        if (timer !== null) window.clearInterval(timer)
      })

      return () => {
        const appUrl = currentEnrollment.value ? appHref(endpointMode.value, customEndpoint.value, status.value) : ''
        const zeroTrustPanel = h('article', { class: 'oc-panel oc-viewing' }, [
          h('div', { class: 'oc-permission' }, [
            h('div', { class: 'oc-permission-copy' }, [
              h('h2', labels.zeroTrust),
              h('p', labels.zeroTrustHelp),
            ]),
            h(NSwitch, { value: zeroTrust.value, disabled: Boolean(busy.value), 'onUpdate:value': (value) => { zeroTrust.value = value === true } }),
          ]),
        ])
        const viewing = zeroTrust.value ? null : h('article', { class: 'oc-panel oc-viewing' }, [
          h('div', { class: 'oc-panel-heading' }, [h('h2', labels.viewingTitle)]),
          h('div', { class: 'oc-permission' }, [
            h('div', { class: 'oc-permission-copy' }, [
              h('strong', labels.allowScreenshot),
              h('p', labels.allowScreenshotHelp),
            ]),
            h(NSwitch, {
              value: allowScreenshot.value,
              disabled: Boolean(busy.value),
              'onUpdate:value': (value) => { allowScreenshot.value = value },
            }),
          ]),
          h('div', { class: 'oc-permission' }, [
            h('div', { class: 'oc-permission-copy' }, [
              h('strong', labels.allowReadonlyStream),
              h('p', labels.allowReadonlyStreamHelp),
            ]),
            h(NSwitch, {
              value: allowReadonlyStream.value,
              disabled: Boolean(busy.value),
              'onUpdate:value': (value) => { allowReadonlyStream.value = value },
            }),
          ]),
        ])
        const mcp = zeroTrust.value ? null : h('article', { class: 'oc-panel oc-viewing' }, [
          h('div', { class: 'oc-panel-heading' }, [h('h2', labels.mcpTitle)]),
          mcpKnown.value && !mcpInstalled.value ? h('div', { class: 'oc-permission' }, [
            h('div', { class: 'oc-permission-copy' }, [h('p', labels.mcpMissing)]),
            h(NButton, {
              size: 'small',
              loading: busy.value === 'mcp-install',
              disabled: Boolean(busy.value),
              onClick: () => { void installMcp() },
            }, { default: () => labels.mcpInstall }),
          ]) : null,
          mcpKnown.value && mcpInstalled.value && !mcpEnabled.value ? h('div', { class: 'oc-permission' }, [
            h('div', { class: 'oc-permission-copy' }, [h('p', labels.mcpDisabled)]),
            h(NButton, {
              size: 'small',
              loading: busy.value === 'mcp-enable',
              disabled: Boolean(busy.value),
              onClick: () => { void enableMcp() },
            }, { default: () => labels.mcpEnable }),
          ]) : null,
          h('div', { class: 'oc-permission' }, [
            h('div', { class: 'oc-permission-copy' }, [
              h('strong', labels.allowMcp),
              h('p', labels.allowMcpHelp),
            ]),
            h(NSwitch, {
              value: allowMcp.value,
              disabled: Boolean(busy.value),
              'onUpdate:value': (value) => { allowMcp.value = value },
            }),
          ]),
        ])
        const children = [
          problem.value ? h(ConnectionProblem, { problem: problem.value, loading: loading.value, onRefresh: () => refresh(true) }) : null,
          h(NSpin, { show: loading.value && busy.value === 'refresh' }, {
            default: () => h(ConnectionStatus, { status: status.value, ready: statusReady.value, loading: busy.value === 'refresh', onRefresh: () => refresh(true) }),
          }),
          zeroTrustPanel,
          viewing,
          mcp,
          !showEditor.value && dirty.value ? h('div', { class: 'oc-viewing-save' }, [
            h(NButton, {
              type: 'primary',
              size: 'small',
              loading: busy.value === 'save',
              disabled: !valid.value || Boolean(busy.value),
              onClick: () => { void saveSettings() },
            }, { default: () => labels.save }),
          ]) : null,
        ]
        if (currentEnrollment.value && !editingConnection.value) {
          children.push(h(ConnectedActions, {
            appUrl,
            disabled: Boolean(busy.value),
            onConfigure: () => { editingConnection.value = true },
          }))
        }
        if (showEditor.value) {
          children.push(
            editingConnection.value ? h(ConnectionEditorIntro, {
              canCancel: true,
              disabled: Boolean(busy.value),
              onCancel: cancelEditing,
            }) : null,
            h(EndpointFields, {
              serviceEnabled: serviceEnabled.value,
              endpointMode: endpointMode.value,
              customEndpoint: customEndpoint.value,
              accessClientId: accessClientId.value,
              accessClientSecret: accessClientSecret.value,
              accessSecretConfigured: accessSecretConfigured.value,
              accessReady: accessReady.value,
              accessRequired: accessRequired.value,
              disabled: Boolean(busy.value),
              'onUpdate:serviceEnabled': (value) => { serviceEnabled.value = value },
              'onUpdate:endpointMode': (value) => {
                if (value !== endpointMode.value) {
                  discardCode()
                  accessClientId.value = baseline.accessClientId
                  accessClientSecret.value = ''
                  accessSecretTouched.value = false
                }
                endpointMode.value = value
              },
              'onUpdate:customEndpoint': (value) => {
                if (value !== customEndpoint.value) discardCode()
                customEndpoint.value = value
              },
              'onUpdate:accessClientId': (value) => { accessClientId.value = value },
              'onUpdate:accessClientSecret': (value) => {
                accessClientSecret.value = value
                accessSecretTouched.value = true
              },
            }),
            h(DeviceFields, {
              official: endpointMode.value === 'official',
              enrolled: currentEnrollment.value,
              heartbeat: heartbeat.value,
              enrollmentCode: enrollmentCode.value,
              codePlaceholder: !enrollmentTouched.value && codeConfigured.value ? labels.configured : '',
              appUrl,
              oauthBusy: busy.value === 'oauth',
              oauthDisabled: !valid.value || dirty.value,
              disabled: Boolean(busy.value) || (endpointMode.value === 'official' && !valid.value),
              'onUpdate:heartbeat': (value) => {
                if (endpointMode.value === 'official') return
                if (typeof value === 'number' && Number.isFinite(value)) heartbeat.value = value
              },
              'onUpdate:enrollmentCode': (value) => {
                enrollmentTouched.value = Boolean(value.trim()) || codeConfigured.value
                enrollmentCode.value = value
              },
              onOauth: () => { void beginOauth() },
            }),
            h('div', { class: 'oc-save' }, [
              h(NButton, {
                type: 'primary',
                loading: busy.value === 'save',
                disabled: !dirty.value || !valid.value || Boolean(busy.value),
                onClick: () => { void saveSettings() },
              }, { default: () => labels.save }),
            ]),
          )
        }
        return h('section', { class: 'oc-page' }, children)
      }
    },
  })

  runtime.register('cloud', {
    apiVersion: 1,
    component: Page,
    styles: [`
      .oc-page { display: grid; gap: 12px; }
      .oc-intro, .oc-device-copy p { max-width: 62rem; margin: 0; color: var(--n-text-color-3, #888); font-size: 13px; line-height: 1.55; text-wrap: pretty; }
      .oc-panel { display: grid; gap: 14px; padding: 16px; border: 1px solid var(--n-border-color, rgba(128,128,128,.24)); border-radius: 8px; }
      .oc-viewing { gap: 0; padding: 4px 0 0; }
      .oc-viewing .oc-panel-heading { padding: 12px 16px 2px; }
      .oc-viewing h2 { margin: 0; font-size: 15px; line-height: 1.4; }
      .oc-permission-copy h2 { font-size: 15px; }
      .oc-permission { display: grid; grid-template-columns: minmax(0, 1fr) auto; align-items: center; gap: 16px; padding: 12px 16px; }
      .oc-permission > .n-switch { align-self: center; margin: 0; }
      .oc-permission + .oc-permission { border-top: 1px solid var(--n-border-color, rgba(128,128,128,.24)); }
      .oc-permission-copy { min-width: 0; display: grid; gap: 4px; }
      .oc-permission-copy strong { font-size: 14px; font-weight: 600; }
      .oc-permission-copy p { margin: 0; color: var(--n-text-color-3, #888); font-size: 12px; line-height: 1.5; text-wrap: pretty; }
      .oc-viewing-save { display: flex; justify-content: flex-end; padding: 0 16px 14px; }
      .oc-connected-panel, .oc-editor-intro { grid-template-columns: minmax(0, 1fr) auto; align-items: center; }
      .oc-panel-heading, .oc-status-title, .oc-switch-row, .oc-actions { display: flex; align-items: center; gap: 12px; }
      .oc-panel-heading, .oc-switch-row { justify-content: space-between; }
      .oc-status-title, .oc-tags, .oc-actions { display: flex; flex-wrap: wrap; gap: 8px; }
      .oc-tags .n-tag { max-width: 100%; }
      .oc-tags .n-tag__content { overflow-wrap: anywhere; white-space: normal; }
      .oc-status-grid, .oc-fields { display: grid; gap: 12px; grid-template-columns: repeat(2, minmax(0, 1fr)); }
      .oc-status-value, .oc-field, .oc-device-copy { min-width: 0; display: grid; align-content: start; gap: 7px; }
      .oc-status-value { gap: 3px; }
      .oc-field-wide { grid-column: 1 / -1; }
      .oc-label, .oc-help { color: var(--n-text-color-3, #888); font-size: 12px; }
      .oc-value, .oc-code { overflow-wrap: anywhere; color: var(--n-text-color-1, inherit); font-size: 13px; font-weight: 500; }
      .oc-code { font-family: var(--onekvm-font-mono, ui-monospace, "SFMono-Regular", Menlo, Consolas, monospace); font-feature-settings: "tnum" 1, "zero" 1; font-variant-numeric: tabular-nums slashed-zero; }
      .oc-save { display: flex; justify-content: flex-end; }
      .oc-problem-copy { margin: 0 0 6px; line-height: 1.6; text-wrap: pretty; }
      .oc-problem-actions { display: flex; flex-wrap: wrap; margin-top: 12px; }
      .oc-diagnostics { margin-top: 12px; font-size: 12px; }
      .oc-diagnostics summary { cursor: pointer; width: fit-content; padding: 4px 0; }
      .oc-diagnostics summary:focus-visible { outline: 2px solid currentColor; outline-offset: 3px; }
      .oc-diagnostics pre { margin: 8px 0 0; white-space: pre-wrap; overflow-wrap: anywhere; font-family: var(--onekvm-font-mono, monospace); font-size: 12px; }
      @media (max-width: 719px) {
        .oc-status-grid, .oc-fields { grid-template-columns: minmax(0, 1fr); }
        .oc-panel-heading { align-items: flex-start; }
        .oc-permission { align-items: center; }
        .oc-connected-panel, .oc-editor-intro { grid-template-columns: minmax(0, 1fr); }
      }
    `],
  })
})()
