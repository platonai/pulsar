"use strict";

// Theme bootstrap. Loaded from <head>, so it runs before the stylesheet is parsed and the
// first paint already has the right palette instead of flashing dark on a light page.
  (() => {
    const root = document.documentElement;
    let choice = 'auto';
    try { choice = localStorage.getItem('b4.agent.web.theme') || 'auto'; } catch (ignored) { /* file:// */ }
    if (choice !== 'light' && choice !== 'dark') choice = 'auto';
    const prefersDark = !window.matchMedia || window.matchMedia('(prefers-color-scheme: dark)').matches;
    root.dataset.theme = choice === 'auto' ? (prefersDark ? 'dark' : 'light') : choice;
    root.dataset.themeChoice = choice;
  })();

/**
 * The console needs a parsed DOM, and this file is loaded from <head> so that the bootstrap
 * above beats the first paint; the app itself therefore waits for the document.
 */
const boot = () => {

  // ---------------------------------------------------------------------------
  // i18n — Chinese (default) and English dictionaries, plus application logic
  // ---------------------------------------------------------------------------
  const STORE_LANG = 'b4.agent.web.lang';
  const I18N = {
    zh: {
      'page.title': 'Browser4: 一个浏览器驱动所有浏览器',
      'page.description': 'Browser4：在浏览器里提交 agent 任务、实时看每一步、插话、停止、读结果。',
      'sidebar.aria.label': '工作区与会话',
      'sidebar.title': '工作区 · 会话',
      'sidebar.refresh.title': '刷新会话列表',
      'sidebar.collapse.title': '收起侧边栏',
      'sidebar.tree.aria': '按工作区分组的会话',
      'sidebar.empty': '还没有会话。提交一个任务，它就会出现在这里。',
      'sidebar.new.title': '开一个新会话',
      'sidebar.new': '＋ 新会话',
      'sidebar.expand.title': '展开工作区与会话侧边栏',
      'nav.tasks.aria': '任务切换',
      'nav.dock.aria': '快捷操作',
      'top.browsers.title': '查看所有可用浏览器通道',
      'top.browsers': '🌐 浏览器',
      'top.showcase': '📚 案例',
      'top.status': '📊 状态',
      'top.pages': '📸 截图',
      'top.settings.title': '任务模型、推理强度与界面外观',
      'top.settings': '⚙ 设置',
      'lang.title': '切换语言',
      'lang.zh': '中文',
      'lang.en': 'EN',
      'idle.title': '一个浏览器驱动所有浏览器',
      'idle.subtitle': '一句话说清要它做什么。它会在浏览器里打开页面、点击、读取，把结果和写出的文件交回来。',
      'backend.disconnected': '连不上后端 ',
      'backend.reason1': '后端没启动，或者地址/端口不对。在终端里运行',
      'backend.reason2': '（源码树用',
      'backend.reason3': '）即可拉起默认的',
      'backend.reason4': '端口。',
      'backend.address_hint': '地址不对？在地址栏后面加上 <code>?backend=http://主机:端口</code> 再打开本页。',
      'backend.retry': '重新检测',
      'backend.ignore': '先不管',
      'run.toggle.title': '收起 / 展开执行过程',
      'run.no_task': '还没有任务',
      'run.idle': '空闲',
      'run.source.title': '步骤的传输方式',
      'run.intent.title': '下一步意图',
      'run.stop': '停止任务',
      'run.live_note.no_task': '还没有任务。在下面写一句话就开始。',
      'run.steps.aria': '任务的实时步骤',
      'run.empty.title': '它会在浏览器里替你做。',
      'run.empty.subtitle': '模型每一步打算做什么会出现在这里；具体的工具调用折叠在每一步里，想看再展开。',
      'run.jump': '有新步骤 · 跳到最新 ↓',
      'result.title': '结果',
      'result.copy.title': '把结论 + 所有分区拼成人类可读的纯文本复制',
      'result.copy': '复制文本',
      'result.download.title': '下载一份 Markdown 文件',
      'result.copyjson.title': '原始 JSON（给脚本用）',
      'result.copyjson': '复制 JSON',
      'result.rawjson': '原始 JSON（给脚本用）',
      'task.placeholder': '用一句话说清要它做什么，例如：打开 HN，把首页前 5 条新闻的标题和分数列出来。',
      'task.aria': '任务描述',
      'workspace.title': '新任务在哪个目录里就地读写（工作区必须已存在）',
      'workspace.label': '工作区',
      'workspace.temporary': '临时工作区',
      'workspace.refresh.title': '重新读取工作区列表',
      'composer.min.title': '最小化输入框',
      'composer.expand.title': '展开输入框',
      'composer.min.aria': '最小化',
      'composer.submit.title': '开始任务（Enter）',
      'composer.submit.aria': '开始任务',
      'llm.aria': '模型与推理强度',
      'llm.model.title': '选模型就定了提供商；不选则跟随后端默认',
      'llm.model': '模型',
      'llm.default': '跟随后端默认',
      'llm.model.reset.title': '还原为跟随后端默认',
      'llm.model.reset.aria': '还原模型',
      'llm.effort.title': '推理强度 / thinking 强度（仅支持的模型生效）',
      'llm.effort': '推理',
      'llm.effort.reset.title': '还原为默认',
      'llm.effort.reset.aria': '还原推理强度',
      'llm.resetall.title': '模型与推理强度一次性还原',
      'llm.resetall': '全部还原',
      'examples.hint': '试试这些：',
      'examples.aria': '示例任务',
      'examples.price_filter': '📗 按价格筛选商品',
      'examples.price_breakdown': '🏷️ 品类与价格分布',
      'examples.table_merge': '🏗️ 复杂表格展开',
      'examples.login_session': '🔐 登录并保持会话',
      'examples.slider_drag': '🛝 拖动滑块',
      'examples.nested_windows': '🖼️ 多层内嵌窗口',
      'examples.request_log': '🛡️ 页面请求记录',
      'examples.page_makeover': '⚡ 批量改造页面',
      'examples.main_content': '📐 自动找正文区域',
      'examples.load_speed': '📊 加载速度对比',
      'examples.highlight_shot': '🔍 高亮后截图',
      'examples.image_download': '📤 图片批量下载',
      'followup.title': '运行中发的这句话有两种送达方式：不勾选＝立刻交给 agent，用来纠正正在进行的这一步；勾选＝先排队，等这一步做完再当作下一步指令',
      'followup.label': '这句立刻生效（纠正当前步骤）',
      'dock.expand.title': '展开输入框',
      'dock.examples.title': '推荐案例',
      'dock.browsers.title': '可用浏览器',
      'dock.settings.title': '设置',
      'fd.examples.title': '推荐案例',
      'fd.examples.more': '📚 更多案例 →',
      'fd.close.aria': '关闭',
      'settings.title': '设置',
      'settings.close': '关闭',
      'settings.model': '任务模型：',
      'settings.model_hint': '选模型就确定了提供商；不选则跟随后端默认。只影响之后提交的任务',
      'settings.effort': '推理强度：',
      'settings.effort_hint': 'thinking 强度，仅支持的模型生效；不选则由模型决定',
      'settings.theme': '界面外观：',
      'settings.theme_hint': '跟随系统时，系统切换深浅色这里会立刻跟上；选择会记住',
      'settings.theme.auto': '跟随系统',
      'settings.theme.light': '浅色',
      'settings.theme.dark': '深色',
      'settings.system_config': '🛠 系统配置',
      'settings.system_config_hint': '运行时配置覆盖与系统信息',
      'settings.skills': '🧩 技能管理',
      'settings.skills_hint': '已注册技能与自动生成的草稿',
      'confirm.title': '确认',
      'confirm.cancel': '取消',
      'confirm.ok': '确认',
      'folder.title': '选择工作区文件夹',
      'folder.cancel': '取消',
      'folder.up.title': '上一级',
      'folder.up': '↑ 上级',
      'folder.home.title': '回到根列表',
      'folder.home': '⌂ 起始位置',
      'folder.list.aria': '文件夹列表',
      'folder.pick': '选这个文件夹',
      'browsers.title': '可用浏览器通道',
      'browsers.close': '关闭',
      'browsers.hint': 'Browser4 已注册 {count} 个浏览器通道，在启动任务时通过 <code>--browser</code> 或会话 capability <code>browser</code> 选择。通过 Browser4 Extension 接入的浏览器也列在下方。',
      'browsers.list.aria': '浏览器列表',
      'browsers.loading': '加载中…',
      'apikey.title': '这个模型还没有配置 API KEY',
      'apikey.reset': '换回后端默认模型',
      'apikey.keep': '仍然使用',
      'noscript': '这个页面需要启用 JavaScript 才能提交任务。',
      'duration.sec': '秒',
      'duration.min': '分',
      'duration.min_sec_fmt': '{min} 分 {sec} 秒',
      'duration.sec_fmt': '{sec} 秒',
      'status.queued': '排队中',
      'status.running': '运行中',
      'status.done': '已完成',
      'status.failed': '失败',
      'status.cancelled': '已停止',
      'status.notfound': '未找到',
      'status.unknown': '状态未知',
      'status.idle': '空闲',
      'backend.connected': '后端已连接',
      'backend.disconnected': '后端未连接',
      'backend.checking': '正在检查后端…',
      'source.sse': '实时流',
      'source.sse.title': '步骤由后端 SSE 实时推送',
      'source.poll': '轮询',
      'source.poll.title': '实时流不可用，改为轮询步骤（不影响使用）',
      'step.count': '{count} 步',
      'result.badge.done': '已完成',
      'result.badge.failed': '失败',
      'result.badge.cancelled': '已停止',
      'step.group.tool.title': '工具调用',
      'step.group.tool.count': '{count} 次工具调用',
      'step.badge.running': '执行中',
      'step.badge.failed': '失败',
      'step.badge.done': '完成',
      'step.details.error_code': '错误码：',
      'step.details.tool_output': '工具输出（{count} 字符）',
      'step.details.truncated': '…（已截断，完整内容看 trace）',
      'step.details.next': '下一步',
      'step.toggle.expand': '展开',
      'step.toggle.collapse': '收起',
      'step.model_thinking': '模型的思路',
      'step.followup.effective_you': '你的补充指令（已生效）',
      'step.followup.effective_interrupt': '你的插话（已生效）',
      'step.followup.not_delivered': '插话没有送到',
      'step.auth.pending': '等待授权：',
      'step.auth.action': '一次受保护的操作',
      'step.auth.requested': '需要你批准',
      'step.auth.denied_prefix': '被拒绝：',
      'step.question.title': '需要你回答',
      'step.question.placeholder': '输入回答…',
      'step.question.placeholder_choice': '选择上面的选项',
      'step.question.send': '回答',
      'step.question.answered': '已回答：{answer}',
      'step.question.expired': '未回答：{reason}',
      'step.question.not_delivered': '未送达：{reason}',
      'section.findings': '发现',
      'section.fields': '字段',
      'section.files': '文件',
      'section.problems': '问题',
      'section.links': '链接',
      'section.workspace': '工作区',
      'section.next': '下一步',
      'section.sql': 'SQL 查询',
      'section.page': '页面内容',
      'section.timings': '耗时',
      'section.evidence': '证据',
      'section.summary': '摘要',
      'export.stats': '统计',
      'export.result': '结果',
      'error.unknown': '未知错误',
      'error.timeout': '请求超时（后端可能还在启动，稍后再试）',
      'error.no_backend': '连不上后端 ',
      'error.task_no_result': '这个任务还没有结果（可能刚跑完或已过期）',
      'error.task_jump_failed': '切不到那个任务：',
      'running': '正在执行…',
      'finished.done': '已做完',
      'finished.notdone': '未完成',
      'ui.theme.light': '外观：浅色',
      'ui.theme.dark': '外观：深色',
      'ui.theme.auto': '外观：跟随系统',
      'provider.openrouter': 'OpenRouter（聚合）',
      'provider.moonshot': '月之暗面（Kimi）',
      'provider.volcengine': '火山引擎（豆包）',
      'provider.bailian': '阿里云百炼（通义）',
      'provider.zhipu': '智谱 AI（GLM）',
      'effort.default': '默认（模型决定）',
      'effort.low': '低（快，够用）',
      'effort.medium': '中（平衡）',
      'effort.high': '高（慢，深度思考）',
      'effort.off': '关闭（纯执行）',
      'stat.elapsed': '已运行',
      'stat.token': 'tokens',
      'stat.steps': '步骤',
      'stat.tools': '工具',
      'stat.answer_empty': '（还没有答案）',
      'steer.placeholder': '插一句话：agent 会在下一轮看到它，不会打断当前任务。例如：用中文回答 · 只看前 3 条 · 结果整理成表格。',
      'export.stats_line': '**统计**：',
      'export.result_prefix': '结果: ',
      'export.stats_prefix': '统计: ',
      'step.tool.result': '{tool} 的结果',
      'step.badge.in_progress': '进行中',
      'step.intent.title': '下一步',
      'step.intent.digest': '下一步：{text}',
      'step.auth.request': '（请求 {id}）',
      'step.auth.reason': '，原因：{reason}',
      'step.auth.guidance': ' — 网页控制台不能审批，请在终端 agent run -i 里处理。',
      'step.goal.title': '目标（引擎每轮都会钉住它）',
      'step.plan.progress': '计划进度 {done}/{steps}',
      'step.plan.pending': '（{count} 步待做）',
      'step.usage.round': '第 {turn} 轮 · {tokens} tokens',
      'step.details.structured': '结构化细节',
      'step.lifecycle.created': '任务已创建，等待执行',
      'step.lifecycle.started': '开始执行',
      'step.lifecycle.done': '任务完成',
      'step.lifecycle.failed': '任务失败',
      'step.lifecycle.cancelled': '任务已停止',
      'step.hint.title': '可以这样处理',
      'step.hint.inline': '可以这样处理：',
      'step.round.divider': '── 第 {turn} 轮 · {time} ──',
      'live.queued': '任务已进入队列，等待后端开始…',
      'live.running': '正在执行。每一步都会出现在这里；慢的时候是在等页面或模型。',
      'live.heartbeat': '还在运行：最近 {seconds} 秒没有新步骤（模型思考或长工具调用），不是卡死。',
      'live.poll.no_stream': '浏览器不支持实时流，已自动切换为轮询',
      'live.poll.disconnected': '实时流断开，已自动切换为轮询（不影响使用）',
      'live.sync': '正在同步任务步骤…',
      'live.resynced': '部分早期步骤已被后端清理，从最新的一段继续显示',
      'live.log.gone_running': '任务似乎还在运行，但后端已经读不到它的步骤日志（可能后端重启过）。可以稍后重新打开这个任务看结果。',
      'live.log.gone': '后端查不到这个任务的事件了（可能重启过或已被清理）。',
      'live.sync.failed': '同步步骤失败：{reason}（会自动重试）',
      'submit.empty': '先写一句话：要它打开哪个页面、拿到什么。',
      'submit.submitting': '正在提交任务…',
      'submit.elapsed_zero': '⏱ 0.0 秒',
      'submit.no_task_id': '后端没有返回任务 ID：{detail}',
      'submit.empty_response': '(空响应)',
      'submit.submitted': '任务已提交，正在等第一步…（第一次运行要先启动浏览器，可能 10–60 秒）',
      'submit.failed': '提交失败：{reason}',
      'submit.failed.title': '提交失败',
      'finish.note.failed': '任务失败，原因见结果的红色提示。',
      'finish.note.cancelled': '任务已停止。已经完成的步骤仍保留在上面。',
      'finish.note.reading': '任务结束，正在读取结果…',
      'finish.note.failed_retry': '任务失败。原因见结果的红色提示；可以改一下任务再试。',
      'finish.note.done': '任务结束。结果在下面的「结果」里；想接着做，就在同一个会话里写下一句，或点结果里的「接着做」。',
      'finish.toast.done': '任务完成',
      'finish.toast.failed': '任务失败，看看结果里的原因',
      'stat.rounds': '轮数',
      'stat.tool_calls': '工具调用',
      'stat.tool_failures': '（{count} 次失败）',
      'stat.cache_hit': '缓存命中',
      'stat.model_requests': '模型请求',
      'stat.request_count': '{count} 次',
      'result.retry': '重试这个任务',
      'result.retry.toast': '重新执行同一个任务',
      'result.failure.fallback': '任务没有正常完成，具体原因见上面的步骤。',
      'result.no_result_hint': '没有拿到结构化结果。上面的「执行过程」就是它这次做的全部动作；失败原因通常写在红色提示里。',
      'result.partial_output': '中断前的输出',
      'result.no_text_answer': '模型没有留下文字结论，下面是它整理出的结构化结果。',
      'result.engine_summary': '引擎记录的摘要（{chars}）',
      'result.copy_path': '复制路径',
      'result.path_copied': '路径已复制',
      'result.file.open': '查看文件：{path}',
      'result.workspace.open': '浏览目录：{path}',
      'file.title.dir': '工作区目录',
      'file.close': '关闭',
      'file.copy_path': '复制路径',
      'file.open': '查看',
      'file.loading': '读取中…',
      'file.empty': '（这个目录是空的）',
      'file.binary': '二进制文件，无法以文本预览',
      'file.truncated': '只显示了开头一部分（文件共 {size}）',
      'file.failed': '读取失败：{reason}',
      'result.none': '还没有结果',
      'result.next.title': '点击直接执行：{text}',
      'result.next.go': '执行 →',
      'result.next.started': '已开始：{text}',
      'result.next.section': '接着做（点一下直接执行）',
      'section.conclusion': '结论',
      'section.sql_rows': 'SQL 查询结果（{count} 行）',
      'section.page_summary': '页面摘要',
      'section.failure_evidence_detail': '结构化失败证据（系统判定）',
      'hint.route': '后端没有这个接口，可能是版本太旧：升级后会恢复。',
      'hint.no_backend': '确认后端在运行：在终端执行 browser4-cli open https://example.com（源码树用 pwsh ./b4w.ps1 open https://example.com），再点「重新检测」。',
      'hint.token_budget': 'Token 预算用完了。可以在终端用 agent run --token-budget <更大的数> 继续，或把任务拆小。',
      'hint.noop_limit': '连续几轮没有进展，引擎主动停了。把任务说得更具体，或先在终端 agent run -i 里试。',
      'hint.cancelled': '任务是你自己停掉的，已完成的部分仍在上面。',
      'hint.missing_key': '后端还没配置模型 Key。设置 DEEPSEEK_API_KEY / OPENROUTER_API_KEY 等环境变量后重启后端。',
      'hint.needs_approval': '任务需要授权。请在终端 agent run -i 里逐项审批，网页控制台不能代为批准。',
      'hint.browser': '浏览器可能没启动或端口被占用。打开「状态面板」看看，或重启后端。',
      'steer.no_task': '当前没有在跑的任务；直接把它写成新任务吧',
      'steer.queued': '已排队',
      'steer.accepted_suffix': ' · 生效后会在步骤里出现',
      'steer.not_delivered': '任务已结束，这句没有送到',
      'steer.failed': '插话失败：{reason}',
      'cancel.no_task': '当前没有在跑的任务',
      'cancel.confirm.title': '停止这个任务？',
      'cancel.confirm.body': '已经做出的修改不会回滚，但你会立刻拿回控制权。任务会在下一个检查点退出。',
      'cancel.requested': '已请求停止，等它收尾…',
      'cancel.stopping': '正在停止…（agent 会在下一个检查点退出）',
      'cancel.failed': '停止失败：{reason}',
      'confirm.auto_cancel': '({count} 秒后自动取消)',
      'confirm.auto_cancel.final': '(自动取消)',
      'followup.mode.queue': '等这一步做完再继续',
      'followup.switched.queue': '已切换：这句话会排队，等当前这一步做完后再作为下一步指令交给 agent',
      'followup.switched.steer': '已切换：这句话会立刻交给 agent，用来纠正正在进行的这一步',
      'composer.steer.title': '发送插话（Enter）',
      'composer.steer.aria': '发送',
      'load.busy': '先等当前任务结束，或点「停止任务」',
      'load.reading': '正在读取任务 {id}…',
      'load.task_label': '任务 {id}',
      'load.replay_done': '正在读取这个任务已经做过的步骤…',
      'load.replay_running': '已连接到任务 {id}，正在同步它已经做过的步骤…',
      'load.not_found': '找不到这个任务。确认「会话」选对了，或者它已经被后端清理。',
      'load.failed': '读取任务失败：{reason}',
      'workspace.none': '（还没有历史工作区）',
      'workspace.stale': '{path}（不在当前会话列表里）',
      'workspace.browse': '📁 浏览文件夹…',
      'workspace.set': '工作区设为 {path}',
      'workspace.toast.set': '新任务会写进 {path}',
      'workspace.toast.temp': '新任务使用临时工作区',
      'browsers.load_failed': '加载失败：{reason}',
      'browsers.ext.title': 'Browser4 Extension 接入 · {count} 个',
      'browsers.ext.title_detail': 'Browser4 Extension 接入 · {total} 个（已连接 {connected}，等待中 {pending}）',
      'browsers.ext.section': 'Browser4 Extension 接入',
      'browsers.ext.wait': 'Browser4 Extension 尚未连接，在浏览器中打开扩展并点「连接」按钮。',
      'browsers.ext.hint': '通过 Browser4 Chrome/Edge 扩展连接后，这里会显示它接入的浏览器。 可用 browser4-cli attach --extension 创建等待连接的会话。',
      'browsers.browser': '浏览器',
      'browsers.connected': '已连接',
      'browsers.pending': '等待中',
      'browsers.version': '版本:',
      'browsers.session': '会话:',
      'browsers.channel': '请求通道:',
      'browsers.registered': '已注册浏览器通道 · {count} 个',
      'browsers.fingerprint': '指纹',
      'browsers.source.config': '配置',
      'browsers.source.builtin': '内建',
      'browsers.installed': '已安装',
      'browsers.not_found': '未找到',
      'browsers.binary': '二进制:',
      'browsers.binary.auto': '（由外部库自动查找，未显式配置路径）',
      'browsers.binary.inaccessible': '（二进制不可访问）',
      'browsers.none': '还没有注册的浏览器通道',
      'browser.info.launched': 'Browser4 启动',
      'browser.info.cdp': 'CDP 附加',
      'browser.info.extension': '扩展附加',
      'browser.info.swarm': 'Swarm',
      'browser.info.browser_unknown': '浏览器',
      'browser.info.chip_title': '连接方式：{method}\n实际浏览器：{target}\n原因：{reason}',
      'browser.info.headless_suffix': '· headless',
      'browser.info.supervised_suffix': '· supervised',
      'folder.start': '起始位置',
      'folder.hint.pick': '先选一个位置，再逐级进入文件夹',
      'folder.empty.sub': '这个文件夹里没有子文件夹',
      'folder.empty.roots': '没有可用的位置',
      'folder.enter': '进入 ›',
      'folder.loading': '正在读取…',
      'folder.load_failed': '读取失败：{reason}',
      'session.label': '会话 {name}',
      'session.default': '默认会话',
      'session.task_count': '{count} 个任务',
      'session.turn_count': '{count} 轮上下文',
      'session.current': '当前',
      'session.busy_switch': '先等当前任务结束，或点「停止任务」再切换会话',
      'session.busy_new': '先等任务结束或停止它',
      'session.busy_wait': '先等当前任务结束',
      'session.created': '已换到新会话 {id}',
      'session.restoring': '正在恢复会话 {name} 的上下文…',
      'session.empty_restore': '这个会话还没有可恢复的上下文。在下面写一句话，就会在会话 {name} 里开始。',
      'session.restore_failed': '恢复会话上下文失败：{reason}',
      'session.time_unknown': '时间未知',
      'sidebar.empty_detail': '还没有会话。提交一个任务，它就会出现在这里；指定了 --workspace 的会话会归到对应的工作区。',
      'sidebar.ws.temporary_hint': '没有指定工作区（agent run --workspace）的会话：每次任务写在自己的临时目录里',
      'sidebar.ws.title': '工作区 {path}',
      'sidebar.sessions.more': '还有 {count} 个会话',
      'sidebar.sessions.less': '收起',
      'sidebar.unavailable': '会话列表暂时读不到：{reason}',
      'time.just_now': '刚刚',
      'time.minutes_ago': '{count} 分钟前',
      'time.hours_ago': '{count} 小时前',
      'time.days_ago': '{count} 天前',
      'restore.workspace': '工作区 · {path}',
      'restore.temporary_badge': '临时',
      'restore.compressed': '含压缩记忆',
      'restore.follow_running': '跟随运行中的任务',
      'restore.view_latest': '查看最新任务',
      'restore.continue': '在这个会话继续',
      'restore.turns': '会话对话 · {count} 轮',
      'restore.turns.none': '会话对话 · 没有记录',
      'restore.turns.truncated': '（更早的已省略）',
      'restore.tasks': '这个会话的任务 · {count}',
      'restore.tasks.running': ' · 有任务正在运行',
      'restore.note_temporary': '已恢复会话（临时工作区）。在下面接着写，就会继续这个会话。',
      'restore.note': '已恢复会话。在下面接着写，就会继续这个会话。',
      'turn.task': '任务',
      'turn.model': '模型',
      'turn.tool': '工具',
      'turn.result': '结果',
      'turn.user': '插话',
      'turn.outcome': '结局',
      'turn.record': '记录',
      'task.open': '打开这个任务：{id}',
      'task.temp_dir': '（临时目录）',
      'task.file_count': '{count} 个文件',
      'task.finished_at': '完成于 {time}',
      'llm.model.recommended': '推荐：{provider} 的默认模型',
      'llm.toast.model': '模型设为 {provider} / {model}',
      'llm.toast.effort': '推理强度设为 {value}',
      'llm.toast.model_reset': '模型已还原',
      'llm.toast.effort_reset': '推理强度已还原',
      'llm.toast.reset_all': '模型与推理强度已还原为后端默认',
      'apikey.line.prefix': '已选择 ',
      'apikey.line.suffix': '（{provider}），但后端没有检测到该提供商的 API KEY。提交任务后模型调用会直接失败。',
      'apikey.how.env': '设置环境变量 ',
      'apikey.how.after_env': ' 后重启后端；或在配置文件 ',
      'apikey.how.write': ' 中写入 ',
      'apikey.how.end': '。',
      'apikey.how.config_dir': '（后端 config 目录）',
      'copy.failed': '复制失败，请手动选中',
      'copy.json_done': '结果 JSON 已复制',
      'copy.text_done': '结果文本已复制',
      'download.done': '已下载 {name}',
      'retry.no_text': '没有记住上次的任务文本',
      'retry.toast': '重跑：{text}',
      'backend.toast.still_down': '还是连不上：看看终端里的后端是否启动',
    },
    en: {
      'page.title': 'Browser4: One Browser to Drive Every Browser',
      'page.description': 'Browser4: submit agent tasks in the browser, watch every step live, interject, stop, read results.',
      'sidebar.aria.label': 'Workspaces & Sessions',
      'sidebar.title': 'Workspaces · Sessions',
      'sidebar.refresh.title': 'Refresh session list',
      'sidebar.collapse.title': 'Collapse sidebar',
      'sidebar.tree.aria': 'Sessions grouped by workspace',
      'sidebar.empty': 'No sessions yet. Submit a task and it will appear here.',
      'sidebar.new.title': 'Start a new session',
      'sidebar.new': '＋ New Session',
      'sidebar.expand.title': 'Expand workspaces & sessions sidebar',
      'nav.tasks.aria': 'Task navigation',
      'nav.dock.aria': 'Quick actions',
      'top.browsers.title': 'View all available browser channels',
      'top.browsers': '🌐 Browsers',
      'top.showcase': '📚 Showcase',
      'top.status': '📊 Status',
      'top.pages': '📸 Screenshots',
      'top.settings.title': 'Task model, reasoning effort, and appearance',
      'top.settings': '⚙ Settings',
      'lang.title': 'Switch language',
      'lang.zh': '中文',
      'lang.en': 'EN',
      'idle.title': 'One Browser to Drive Every Browser',
      'idle.subtitle': 'Describe what you want in one sentence. It will open pages, click, read, and return results plus any files it writes.',
      'backend.disconnected': 'Cannot reach backend ',
      'backend.reason1': 'The backend is not running, or the URL/port is wrong. Run',
      'backend.reason2': ' (in source tree use',
      'backend.reason3': ') to start the default',
      'backend.reason4': ' port.',
      'backend.address_hint': 'Wrong address? Add <code>?backend=http://host:port</code> to the address bar and reopen this page.',
      'backend.retry': 'Retry',
      'backend.ignore': 'Dismiss',
      'run.toggle.title': 'Collapse / expand execution log',
      'run.no_task': 'No task yet',
      'run.idle': 'Idle',
      'run.source.title': 'Step delivery method',
      'run.intent.title': 'Next intent',
      'run.stop': 'Stop task',
      'run.live_note.no_task': 'No task yet. Type a sentence below to begin.',
      'run.steps.aria': 'Real-time task steps',
      'run.empty.title': 'It will do it in the browser.',
      'run.empty.subtitle': "The model's plan for each step appears here; detailed tool calls are folded inside each step — click to expand.",
      'run.jump': 'New steps · Jump to latest ↓',
      'result.title': 'Result',
      'result.copy.title': 'Combine the conclusion + all sections into human-readable plain text and copy',
      'result.copy': 'Copy text',
      'result.download.title': 'Download a Markdown file',
      'result.copyjson.title': 'Raw JSON (for scripts)',
      'result.copyjson': 'Copy JSON',
      'result.rawjson': 'Raw JSON (for scripts)',
      'task.placeholder': 'Describe what you want in one sentence, e.g.: Open HN and list the top 5 stories with their scores.',
      'task.aria': 'Task description',
      'workspace.title': 'Which directory the new task reads/writes in place (workspace must already exist)',
      'workspace.label': 'Workspace',
      'workspace.temporary': 'Temporary workspace',
      'workspace.refresh.title': 'Reload workspace list',
      'composer.min.title': 'Minimize input box',
      'composer.expand.title': 'Expand input box',
      'composer.min.aria': 'Minimize',
      'composer.submit.title': 'Start task (Enter)',
      'composer.submit.aria': 'Start',
      'llm.aria': 'Model & reasoning',
      'llm.model.title': 'Choosing a model picks the provider; leave blank to use backend default',
      'llm.model': 'Model',
      'llm.default': 'Backend default',
      'llm.model.reset.title': 'Reset to backend default',
      'llm.model.reset.aria': 'Reset model',
      'llm.effort.title': 'Reasoning / thinking intensity (only works on supported models)',
      'llm.effort': 'Reasoning',
      'llm.effort.reset.title': 'Reset to default',
      'llm.effort.reset.aria': 'Reset reasoning',
      'llm.resetall.title': 'Reset model and reasoning at once',
      'llm.resetall': 'Reset all',
      'examples.hint': 'Try these:',
      'examples.aria': 'Example tasks',
      'examples.price_filter': '📗 Filter products by price',
      'examples.price_breakdown': '🏷️ Category & price breakdown',
      'examples.table_merge': '🏗️ Expand merged table cells',
      'examples.login_session': '🔐 Log in and stay logged in',
      'examples.slider_drag': '🛝 Drag a slider',
      'examples.nested_windows': '🖼️ Nested windows',
      'examples.request_log': '🛡️ Page request log',
      'examples.page_makeover': '⚡ Bulk page makeover',
      'examples.main_content': '📐 Locate the main content',
      'examples.load_speed': '📊 Load speed comparison',
      'examples.highlight_shot': '🔍 Highlight then screenshot',
      'examples.image_download': '📤 Batch image download',
      'followup.title': 'Two ways to deliver this sentence while running: unchecked = hand to agent immediately to correct the current step; checked = queue it as the next instruction after the current step finishes',
      'followup.label': 'Take effect now (correct current step)',
      'dock.expand.title': 'Expand input box',
      'dock.examples.title': 'Recommended examples',
      'dock.browsers.title': 'Available browsers',
      'dock.settings.title': 'Settings',
      'fd.examples.title': 'Recommended examples',
      'fd.examples.more': '📚 More examples →',
      'fd.close.aria': 'Close',
      'settings.title': 'Settings',
      'settings.close': 'Close',
      'settings.model': 'Task model:',
      'settings.model_hint': 'Choosing a model sets the provider; leave blank to use backend default. Only affects tasks submitted after this',
      'settings.effort': 'Reasoning effort:',
      'settings.effort_hint': 'Thinking intensity; only works on supported models; leave blank to let the model decide',
      'settings.theme': 'Appearance:',
      'settings.theme_hint': 'When following system, switching light/dark here follows instantly; your choice is remembered',
      'settings.theme.auto': 'Follow system',
      'settings.theme.light': 'Light',
      'settings.theme.dark': 'Dark',
      'settings.system_config': '🛠 System configuration',
      'settings.system_config_hint': 'Runtime overrides and system info',
      'settings.skills': '🧩 Skills',
      'settings.skills_hint': 'Registered skills and auto-generated drafts',
      'confirm.title': 'Confirm',
      'confirm.cancel': 'Cancel',
      'confirm.ok': 'OK',
      'folder.title': 'Select workspace folder',
      'folder.cancel': 'Cancel',
      'folder.up.title': 'Go up one level',
      'folder.up': '↑ Parent',
      'folder.home.title': 'Back to root',
      'folder.home': '⌂ Start',
      'folder.list.aria': 'Folder list',
      'folder.pick': 'Pick this folder',
      'browsers.title': 'Available browser channels',
      'browsers.close': 'Close',
      'browsers.hint': 'Browser4 has registered {count} browser channels; select one via <code>--browser</code> or session capability <code>browser</code> when starting a task. Browsers connected through the Browser4 Extension are also listed below.',
      'browsers.list.aria': 'Browser list',
      'browsers.loading': 'Loading…',
      'apikey.title': 'This model does not have an API KEY configured',
      'apikey.reset': 'Use backend default model instead',
      'apikey.keep': 'Use it anyway',
      'noscript': 'This page requires JavaScript to submit tasks.',
      'duration.sec': 's',
      'duration.min': 'm',
      'duration.min_sec_fmt': '{min}m {sec}s',
      'duration.sec_fmt': '{sec}s',
      'status.queued': 'Queued',
      'status.running': 'Running',
      'status.done': 'Done',
      'status.failed': 'Failed',
      'status.cancelled': 'Stopped',
      'status.notfound': 'Not found',
      'status.unknown': 'Unknown',
      'status.idle': 'Idle',
      'backend.connected': 'Backend connected',
      'backend.disconnected': 'Backend disconnected',
      'backend.checking': 'Checking backend…',
      'source.sse': 'Live stream',
      'source.sse.title': 'Steps pushed in real-time by backend SSE',
      'source.poll': 'Polling',
      'source.poll.title': 'Live stream unavailable, switched to polling (no impact on usage)',
      'step.count': '{count} steps',
      'result.badge.done': 'Done',
      'result.badge.failed': 'Failed',
      'result.badge.cancelled': 'Stopped',
      'step.group.tool.title': 'Tool calls',
      'step.group.tool.count': '{count} tool calls',
      'step.badge.running': 'Running',
      'step.badge.failed': 'Failed',
      'step.badge.done': 'Done',
      'step.details.error_code': 'Error code:',
      'step.details.tool_output': 'Tool output ({count} chars)',
      'step.details.truncated': '… (truncated, see trace for full content)',
      'step.details.next': 'Next:',
      'step.toggle.expand': 'Expand',
      'step.toggle.collapse': 'Collapse',
      'step.model_thinking': 'Model thinking',
      'step.followup.effective_you': 'Your follow-up (delivered)',
      'step.followup.effective_interrupt': 'Your interrupt (delivered)',
      'step.followup.not_delivered': 'Interrupt not delivered',
      'step.auth.pending': 'Waiting for approval: ',
      'step.auth.action': 'a protected operation',
      'step.auth.requested': 'Needs your approval',
      'step.auth.denied_prefix': 'Denied: ',
      'step.question.title': 'Waiting for your answer',
      'step.question.placeholder': 'Type an answer…',
      'step.question.placeholder_choice': 'Choose one of the options above',
      'step.question.send': 'Answer',
      'step.question.answered': 'Answered: {answer}',
      'step.question.expired': 'Not answered: {reason}',
      'step.question.not_delivered': 'Not delivered: {reason}',
      'section.findings': 'Findings',
      'section.fields': 'Fields',
      'section.files': 'Files',
      'section.problems': 'Problems',
      'section.links': 'Links',
      'section.workspace': 'Workspace',
      'section.next': 'Next steps',
      'section.sql': 'SQL query',
      'section.page': 'Page content',
      'section.timings': 'Timing',
      'section.evidence': 'Evidence',
      'section.summary': 'Summary',
      'export.stats': 'Stats',
      'export.result': 'Result',
      'error.unknown': 'Unknown error',
      'error.timeout': 'Request timed out (backend may still be starting, try again later)',
      'error.no_backend': 'Cannot reach backend ',
      'error.task_no_result': 'This task has no result yet (may have just finished or expired)',
      'error.task_jump_failed': 'Cannot switch to that task: ',
      'running': 'Executing…',
      'finished.done': 'Done',
      'finished.notdone': 'Not done',
      'ui.theme.light': 'Appearance: light',
      'ui.theme.dark': 'Appearance: dark',
      'ui.theme.auto': 'Appearance: follow system',
      'provider.openrouter': 'OpenRouter (aggregator)',
      'provider.moonshot': 'Moonshot (Kimi)',
      'provider.volcengine': 'Volcengine (Doubao)',
      'provider.bailian': 'Alibaba Bailian (Tongyi)',
      'provider.zhipu': 'Zhipu AI (GLM)',
      'effort.default': 'Default (model decides)',
      'effort.low': 'Low (fast, enough)',
      'effort.medium': 'Medium (balanced)',
      'effort.high': 'High (slow, deep thinking)',
      'effort.off': 'Off (pure execution)',
      'stat.elapsed': 'Elapsed',
      'stat.token': 'tokens',
      'stat.steps': 'steps',
      'stat.tools': 'tools',
      'stat.answer_empty': '(no answer yet)',
      'steer.placeholder': 'Interject a sentence: the agent sees it on the next round without interrupting the current task. e.g. Answer in English · only the first 3 · put the result in a table.',
      'export.stats_line': '**Stats**: ',
      'export.result_prefix': 'Result: ',
      'export.stats_prefix': 'Stats: ',
      'step.tool.result': 'Result of {tool}',
      'step.badge.in_progress': 'In progress',
      'step.intent.title': 'Next step',
      'step.intent.digest': 'Next: {text}',
      'step.auth.request': ' (request {id})',
      'step.auth.reason': ', reason: {reason}',
      'step.auth.guidance': ' — the web console cannot approve; handle it in the terminal with agent run -i.',
      'step.goal.title': 'Goal (the engine pins it every round)',
      'step.plan.progress': 'Plan progress {done}/{steps}',
      'step.plan.pending': ' ({count} pending)',
      'step.usage.round': 'Round {turn} · {tokens} tokens',
      'step.details.structured': 'Structured details',
      'step.lifecycle.created': 'Task created, waiting to run',
      'step.lifecycle.started': 'Started',
      'step.lifecycle.done': 'Task finished',
      'step.lifecycle.failed': 'Task failed',
      'step.lifecycle.cancelled': 'Task stopped',
      'step.hint.title': 'What you can do',
      'step.hint.inline': 'What you can do: ',
      'step.round.divider': '── Round {turn} · {time} ──',
      'live.queued': 'Task queued, waiting for the backend to start…',
      'live.running': 'Running. Every step shows up here; slow means it is waiting on a page or the model.',
      'live.heartbeat': 'Still running: no new step for {seconds}s (model thinking or a long tool call) — not stuck.',
      'live.poll.no_stream': 'This browser does not support live streaming; switched to polling automatically',
      'live.poll.disconnected': 'Live stream dropped; switched to polling automatically (no impact)',
      'live.sync': 'Syncing task steps…',
      'live.resynced': 'Some early steps were cleaned up by the backend; continuing from the most recent ones',
      'live.log.gone_running': 'The task seems to still be running, but the backend can no longer find its step log (it may have restarted). You can re-open this task later to read the result.',
      'live.log.gone': 'The backend no longer has events for this task (restarted or cleaned up).',
      'live.sync.failed': 'Failed to sync steps: {reason} (retrying automatically)',
      'submit.empty': 'Write one sentence first: which page to open, and what to bring back.',
      'submit.submitting': 'Submitting the task…',
      'submit.elapsed_zero': '⏱ 0.0s',
      'submit.no_task_id': 'The backend returned no task ID: {detail}',
      'submit.empty_response': '(empty response)',
      'submit.submitted': 'Task submitted, waiting for the first step… (the first run has to start the browser, which can take 10–60s)',
      'submit.failed': 'Submit failed: {reason}',
      'submit.failed.title': 'Submit failed',
      'finish.note.failed': 'The task failed; the reason is in the red notice in the result.',
      'finish.note.cancelled': 'The task was stopped. Completed steps remain above.',
      'finish.note.reading': 'Task finished, reading the result…',
      'finish.note.failed_retry': 'The task failed. The reason is in the red notice in the result; adjust the task and try again.',
      'finish.note.done': 'Task finished. The result is in "Result" below; to continue, write the next sentence in the same session, or click "Continue" in the result.',
      'finish.toast.done': 'Task finished',
      'finish.toast.failed': 'Task failed — check the reason in the result',
      'stat.rounds': 'Rounds',
      'stat.tool_calls': 'Tool calls',
      'stat.tool_failures': ' ({count} failed)',
      'stat.cache_hit': 'Cache hit',
      'stat.model_requests': 'Model requests',
      'stat.request_count': '{count} requests',
      'result.retry': 'Retry this task',
      'result.retry.toast': 'Re-running the same task',
      'result.failure.fallback': 'The task did not complete normally; see the steps above for the details.',
      'result.no_result_hint': 'No structured result was produced. The "execution log" above is everything it did this time; the reason for failure is usually in the red notice.',
      'result.partial_output': 'Output before the interruption',
      'result.no_text_answer': 'The model left no written conclusion; the structured result it assembled follows.',
      'result.engine_summary': 'Summary recorded by the engine ({chars})',
      'result.copy_path': 'Copy path',
      'result.path_copied': 'Path copied',
      'result.file.open': 'Open file: {path}',
      'result.workspace.open': 'Browse folder: {path}',
      'file.title.dir': 'Workspace folder',
      'file.close': 'Close',
      'file.copy_path': 'Copy path',
      'file.open': 'Open',
      'file.loading': 'Reading…',
      'file.empty': '(this folder is empty)',
      'file.binary': 'Binary file — no text preview',
      'file.truncated': 'Only the beginning is shown (file is {size})',
      'file.failed': 'Could not read: {reason}',
      'result.none': 'No result yet',
      'result.next.title': 'Click to run: {text}',
      'result.next.go': 'Run →',
      'result.next.started': 'Started: {text}',
      'result.next.section': 'Next steps (click to run)',
      'section.conclusion': 'Conclusion',
      'section.sql_rows': 'SQL result ({count} rows)',
      'section.page_summary': 'Page summary',
      'section.failure_evidence_detail': 'Structured failure evidence (system verdict)',
      'hint.route': 'The backend does not have this endpoint; it is probably an older version. Upgrading restores it.',
      'hint.no_backend': 'Make sure the backend is running: run browser4-cli open https://example.com in a terminal (from the source tree use pwsh ./b4w.ps1 open https://example.com), then click "Retry".',
      'hint.token_budget': 'The token budget ran out. Continue in a terminal with agent run --token-budget <a bigger number>, or split the task up.',
      'hint.noop_limit': 'Several rounds made no progress, so the engine stopped it. Make the task more specific, or try it in the terminal with agent run -i first.',
      'hint.cancelled': 'You stopped this task yourself; the completed part is still above.',
      'hint.missing_key': 'The backend has no model key configured. Set DEEPSEEK_API_KEY / OPENROUTER_API_KEY (etc.) and restart the backend.',
      'hint.needs_approval': 'The task needs approval. Approve each item in the terminal with agent run -i; the web console cannot approve for you.',
      'hint.browser': 'The browser may not be running or its port is taken. Open the status panel, or restart the backend.',
      'steer.no_task': 'No task is running; just write it as a new task',
      'steer.queued': 'Queued',
      'steer.accepted_suffix': ' · appears in the steps once it takes effect',
      'steer.not_delivered': 'The task already ended; this sentence was not delivered',
      'steer.failed': 'Could not send: {reason}',
      'cancel.no_task': 'No task is running',
      'cancel.confirm.title': 'Stop this task?',
      'cancel.confirm.body': 'Changes already made are not rolled back, but you get control back immediately. The task exits at the next checkpoint.',
      'cancel.requested': 'Stop requested, waiting for it to wind down…',
      'cancel.stopping': 'Stopping… (the agent exits at the next checkpoint)',
      'cancel.failed': 'Stop failed: {reason}',
      'confirm.auto_cancel': '({count}s until auto-cancel)',
      'confirm.auto_cancel.final': '(auto-cancelling)',
      'followup.mode.queue': 'Wait for this step to finish',
      'followup.switched.queue': 'Switched: this sentence is queued and becomes the next instruction after the current step',
      'followup.switched.steer': 'Switched: this sentence goes to the agent immediately to correct the step in progress',
      'composer.steer.title': 'Send message (Enter)',
      'composer.steer.aria': 'Send',
      'load.busy': 'Wait for the current task to finish, or click "Stop task"',
      'load.reading': 'Reading task {id}…',
      'load.task_label': 'Task {id}',
      'load.replay_done': 'Reading the steps this task already ran…',
      'load.replay_running': 'Attached to task {id}, syncing the steps it already ran…',
      'load.not_found': 'Task not found. Check that "Session" is the right one, or the backend may have cleaned it up.',
      'load.failed': 'Could not read the task: {reason}',
      'workspace.none': '(no workspace history yet)',
      'workspace.stale': '{path} (not in the current session list)',
      'workspace.browse': '📁 Browse folders…',
      'workspace.set': 'Workspace set to {path}',
      'workspace.toast.set': 'New tasks will write into {path}',
      'workspace.toast.temp': 'New tasks use a temporary workspace',
      'browsers.load_failed': 'Load failed: {reason}',
      'browsers.ext.title': 'Browser4 Extension access · {count}',
      'browsers.ext.title_detail': 'Browser4 Extension access · {total} (connected {connected}, waiting {pending})',
      'browsers.ext.section': 'Browser4 Extension access',
      'browsers.ext.wait': 'The Browser4 Extension is not connected yet; open the extension in the browser and click "Connect".',
      'browsers.ext.hint': 'Browsers connected through the Browser4 Chrome/Edge extension appear here. Create a session that waits for a connection with browser4-cli attach --extension.',
      'browsers.browser': 'Browser',
      'browsers.connected': 'Connected',
      'browsers.pending': 'Waiting',
      'browsers.version': 'Version:',
      'browsers.session': 'Session:',
      'browsers.channel': 'Attach channel:',
      'browsers.registered': 'Registered browser channels · {count}',
      'browsers.fingerprint': 'Fingerprint',
      'browsers.source.config': 'Config',
      'browsers.source.builtin': 'Built-in',
      'browsers.installed': 'Installed',
      'browsers.not_found': 'Not found',
      'browsers.binary': 'Binary:',
      'browsers.binary.auto': '(found automatically by an external library; no explicit path configured)',
      'browsers.binary.inaccessible': '(binary not accessible)',
      'browsers.none': 'No browser channels registered yet',
      'browser.info.launched': 'Browser4 launched',
      'browser.info.cdp': 'CDP attach',
      'browser.info.extension': 'Extension attach',
      'browser.info.swarm': 'Swarm',
      'browser.info.browser_unknown': 'Browser',
      'browser.info.chip_title': 'Method: {method}\nBrowser: {target}\nWhy: {reason}',
      'browser.info.headless_suffix': ' · headless',
      'browser.info.supervised_suffix': ' · supervised',
      'folder.start': 'Start',
      'folder.hint.pick': 'Pick a location first, then walk into its folders',
      'folder.empty.sub': 'This folder has no subfolders',
      'folder.empty.roots': 'No locations available',
      'folder.enter': 'Open ›',
      'folder.loading': 'Loading…',
      'folder.load_failed': 'Load failed: {reason}',
      'session.label': 'Session {name}',
      'session.default': 'Default session',
      'session.task_count': '{count} tasks',
      'session.turn_count': '{count} turns of context',
      'session.current': 'Current',
      'session.busy_switch': 'Wait for the current task to finish, or click "Stop task" before switching sessions',
      'session.busy_new': 'Wait for the task to finish or stop it first',
      'session.busy_wait': 'Wait for the current task to finish',
      'session.created': 'Switched to new session {id}',
      'session.restoring': 'Restoring the context of session {name}…',
      'session.empty_restore': 'This session has nothing to restore yet. Write a sentence below to start in session {name}.',
      'session.restore_failed': 'Could not restore the session context: {reason}',
      'session.time_unknown': 'unknown time',
      'sidebar.empty_detail': 'No sessions yet. Submit a task and it appears here; sessions started with --workspace are grouped under that workspace.',
      'sidebar.ws.temporary_hint': 'Sessions without a workspace (agent run --workspace): each task writes into its own temporary directory',
      'sidebar.ws.title': 'Workspace {path}',
      'sidebar.sessions.more': '{count} more sessions',
      'sidebar.sessions.less': 'Show less',
      'sidebar.unavailable': 'Cannot read the session list right now: {reason}',
      'time.just_now': 'just now',
      'time.minutes_ago': '{count} min ago',
      'time.hours_ago': '{count} h ago',
      'time.days_ago': '{count} d ago',
      'restore.workspace': 'Workspace · {path}',
      'restore.temporary_badge': 'Temp',
      'restore.compressed': 'compressed memory',
      'restore.follow_running': 'Follow the running task',
      'restore.view_latest': 'View the latest task',
      'restore.continue': 'Continue in this session',
      'restore.turns': 'Session transcript · {count} turns',
      'restore.turns.none': 'Session transcript · nothing recorded',
      'restore.turns.truncated': ' (earlier entries omitted)',
      'restore.tasks': 'Tasks in this session · {count}',
      'restore.tasks.running': ' · a task is running',
      'restore.note_temporary': 'Session restored (temporary workspace). Keep writing below to continue it.',
      'restore.note': 'Session restored. Keep writing below to continue it.',
      'turn.task': 'Task',
      'turn.model': 'Model',
      'turn.tool': 'Tool',
      'turn.result': 'Result',
      'turn.user': 'Interject',
      'turn.outcome': 'Outcome',
      'turn.record': 'Record',
      'task.open': 'Open this task: {id}',
      'task.temp_dir': ' (temporary dir)',
      'task.file_count': '{count} files',
      'task.finished_at': 'finished {time}',
      'llm.model.recommended': 'Recommended: the default model of {provider}',
      'llm.toast.model': 'Model set to {provider} / {model}',
      'llm.toast.effort': 'Reasoning effort set to {value}',
      'llm.toast.model_reset': 'Model reset',
      'llm.toast.effort_reset': 'Reasoning effort reset',
      'llm.toast.reset_all': 'Model and reasoning effort reset to the backend default',
      'apikey.line.prefix': 'Selected ',
      'apikey.line.suffix': ' ({provider}), but the backend detected no API KEY for this provider. Model calls will fail right after you submit.',
      'apikey.how.env': 'Set the environment variable ',
      'apikey.how.after_env': ' and restart the backend; or write it into the config file ',
      'apikey.how.write': ' as ',
      'apikey.how.end': '.',
      'apikey.how.config_dir': '(the backend config directory)',
      'copy.failed': 'Copy failed; select it manually',
      'copy.json_done': 'Result JSON copied',
      'copy.text_done': 'Result text copied',
      'download.done': 'Downloaded {name}',
      'retry.no_text': 'No previous task text remembered',
      'retry.toast': 'Re-running: {text}',
      'backend.toast.still_down': 'Still unreachable: check that the backend is running in your terminal',
    },
  };

  /** Current language: an explicit choice ('zh' | 'en'), else the browser's, else English. */
  function currentLang() {
    const stored = readStore(STORE_LANG);
    if (stored === 'en' || stored === 'zh') return stored;
    // First visit: follow the browser. A Chinese browser gets Chinese, everything else English.
    const preferred = navigator.language || navigator.userLanguage || '';
    return /^zh/i.test(preferred) ? 'zh' : 'en';
  }

  /** Translate a key to the current language, with optional {placeholder} substitution. */
  function t(key, params) {
    const dict = I18N[currentLang()] || I18N.zh;
    let str = dict[key] ?? I18N.zh[key] ?? key;
    if (params) {
      for (const [k, v] of Object.entries(params)) {
        str = str.replace(new RegExp('\\{' + k + '\\}', 'g'), String(v));
      }
    }
    return str;
  }

  /** Apply language to all HTML elements marked with data-i18n, data-i18n-title, data-i18n-placeholder. */
  function applyLanguage() {
    const lang = currentLang();
    document.documentElement.lang = lang === 'en' ? 'en' : 'zh-CN';

    document.querySelectorAll('[data-i18n]').forEach((el) => {
      if (el.dataset.i18nHtml) el.innerHTML = t(el.dataset.i18n);
      else el.textContent = t(el.dataset.i18n);
    });
    document.querySelectorAll('[data-i18n-title]').forEach((el) => {
      el.title = t(el.dataset.i18nTitle);
    });
    document.querySelectorAll('[data-i18n-placeholder]').forEach((el) => {
      el.placeholder = t(el.dataset.i18nPlaceholder);
    });
    document.querySelectorAll('[data-i18n-aria]').forEach((el) => {
      el.setAttribute('aria-label', t(el.dataset.i18nAria));
    });
    document.querySelectorAll('[data-i18n-content]').forEach((el) => {
      el.setAttribute('content', t(el.dataset.i18nContent));
    });

    // Update document title and meta
    if (document.title) document.title = t('page.title');
    const metaDesc = document.querySelector('meta[name="description"]');
    if (metaDesc) metaDesc.content = t('page.description');

    // The run and result headings are owned by the view once a task exists: the model-written
    // title (or the instruction standing in for it) replaced the `data-i18n` empty-state text,
    // so re-render them from state instead of leaving the static translation in place.
    refreshTaskHeading();
    if (!$('resultCard').classList.contains('hidden')) {
      renderResultHeading(state.resultWord, state.resultTaskId);
    }
  }

  /** Set language and persist it. */
  function setLanguage(lang) {
    writeStore(STORE_LANG, lang);
    applyLanguage();
  }

  // ---------------------------------------------------------------------------
  // Constants
  // ---------------------------------------------------------------------------
  const SAME_ORIGIN = /^https?:$/.test(location.protocol);
  const DEFAULT_BACKEND = 'http://127.0.0.1:18182';
  const STORE_BACKEND = 'b4.agent.web.backend';
  /** The sidebar's own preferences (collapsed panel, folded workspace groups). */
  const STORE_SIDEBAR = 'b4.agent.web.sidebar';
  /** The workspace new tasks run in (`''` = per-task temporary directory). */
  const STORE_WORKSPACE = 'b4.agent.web.workspace';
  /** Durable preference for a shrunk composer dock while it is floating bottom-right. */
  const STORE_COMPOSER_MIN = 'b4.agent.web.composer.min';
  /** Auto-saved composer draft — survives reload so nothing is lost on a crash/refresh. */
  const STORE_COMPOSER_TEXT = 'b4.agent.web.composer.text';
  /** Per-session model override, stored as `provider|model` (`''` = backend default). */
  const STORE_MODEL = 'b4.agent.web.model';
  /** Per-session reasoning effort override (`''` = model default). */
  const STORE_EFFORT = 'b4.agent.web.effort';
  /** How often the workspace/session tree refreshes while the tab is visible. */
  const SIDEBAR_REFRESH_MS = 15000;
  /** Sessions shown per workspace group before the rest fold behind a "more" toggle. */
  const SIDEBAR_SESSION_LIMIT = 5;
  /** Palette choice: `auto` (follow the OS), `light` or `dark`. */
  const STORE_THEME = 'b4.agent.web.theme';

  /**
   * Each provider → a curated list of well-known model names users can pick from.
   * The first entry is providers.json's defaultModel; the rest are popular alternatives.
   * The console renders these as `<optgroup>`s (one per provider) in a single model
   * dropdown — picking a model therefore also picks the provider.
   */
  const PROVIDER_MODELS = {
    deepseek:   ['deepseek-flash', 'deepseek-v4-flash', 'deepseek-v4-pro'],
    openrouter: ['openai/gpt-6.1-sol', 'openai/gpt-6-astra', 'anthropic/claude-sonnet-5.5', 'anthropic/claude-opus-5.5',
                 'google/gemini-3.8-flash', 'deepseek/deepseek-flash', 'moonshotai/kimi-k3.1-pro', 'x-ai/grok-4.7'],
    openai:     ['gpt-6.1-sol', 'gpt-6-astra', 'gpt-6-sol', 'gpt-6-luna'],
    anthropic:  ['claude-sonnet-5.5', 'claude-opus-5.5', 'claude-haiku-5.5', 'claude-fable-5.1'],
    moonshot:   ['kimi-k3.1-pro', 'kimi-k3.1-pro-highspeed', 'kimi-k3'],
    volcengine: ['doubao-seed-2-1-pro-260915'],
    bailian:    ['qwen3.8-max', 'qwen3.8-flash', 'qwen3.7-max'],
    zhipu:      ['glm-5.3', 'glm-5.3-flash'],
    gemini:     ['gemini-3.8-flash', 'gemini-3.6-flash'],
    mistral:    ['mistral-large-4', 'mistral-small-2603'],
    xai:        ['grok-4.5', 'grok-4.7'],
    groq:       ['openai/gpt-oss-120b', 'openai/gpt-oss-20b'],
  };

  /**
   * English fallback labels for the model dropdown's `<optgroup>`s. The localized label is
   * `provider.<name>` in the dictionary; a provider without such a key keeps this name.
   */
  const PROVIDER_DISPLAY = {
    deepseek:   'DeepSeek',
    openrouter: 'OpenRouter',
    openai:     'OpenAI',
    anthropic:  'Anthropic',
    moonshot:   'Moonshot',
    volcengine: 'Volcengine',
    bailian:    'Bailian',
    zhipu:      'Zhipu AI',
    gemini:     'Google Gemini',
    mistral:    'Mistral',
    xai:        'xAI',
    groq:       'Groq',
  };
  function providerLabel(name) {
    const key = 'provider.' + name;
    const dict = I18N[currentLang()] || I18N.zh;
    if (dict[key]) return dict[key];
    return PROVIDER_DISPLAY[name] || name;
  }

  /**
   * Reasoning-effort choices, shared by the composer's picker and the same pair in the
   * settings dialog. The blank value means "let the model decide".
   * Second column is an i18n key resolved at use time so language switches propagate.
   */
  const EFFORT_OPTIONS = [
    ['', 'effort.default'],
    ['low', 'effort.low'],
    ['medium', 'effort.medium'],
    ['high', 'effort.high'],
    ['off', 'effort.off'],
  ];

  /** Event names the backend publishes on the SSE step stream. */
  const SSE_EVENT_TYPES = [
    'task.created', 'task.started', 'task.titled', 'round.start', 'tool.call', 'tool.result',
    'model.text', 'model.intent', 'steer', 'steering.undelivered', 'follow_up', 'follow_up.undelivered',
    'run.usage', 'task.done', 'task.failed', 'task.cancelled',
    'verify.verdict', 'gate.evaluated', 'repair.round', 'repair.exhausted',
    'finish.repair', 'finish.amend', 'nudge', 'isolation.merge',
    'access.requested', 'access.resolved',
    'question.asked', 'question.answered', 'question.expired',
    'goal.pinned', 'plan.update', 'goal.changed',
    'browser.channel.selected',
  ];

  /** The composer's two placeholder texts live in the dictionary (`task.placeholder`,
   *  `steer.placeholder`) and are resolved at use time so a language switch sticks. */
  function composerPlaceholder(running) {
    return t(running ? 'steer.placeholder' : 'task.placeholder');
  }

  /** Storage that never throws: file:// pages and private modes can refuse it. */
  function readStore(key) {
    try { return localStorage.getItem(key); } catch (ignored) { return null; }
  }
  function writeStore(key, value) {
    try { localStorage.setItem(key, value); } catch (ignored) { /* memory-only session */ }
  }

  // ---------------------------------------------------------------------------
  // Appearance
  // ---------------------------------------------------------------------------
  // The palette is two token blocks in the stylesheet (`:root` and
  // `:root[data-theme="light"]`), and the head bootstrap has already set the attribute
  // before the first paint. These two functions only keep it, the stored choice and the
  // dialog in step; "auto" resolves against the OS every time it is applied, so a system
  // switch is picked up without a reload.

  /** The stored choice, normalized: anything unrecognized means "follow the system". */
  function themeChoice() {
    const stored = readStore(STORE_THEME);
    return stored === 'light' || stored === 'dark' ? stored : 'auto';
  }

  /** Apply and persist a choice (`auto` | `light` | `dark`). */
  function applyThemeChoice(choice) {
    const next = choice === 'light' || choice === 'dark' ? choice : 'auto';
    writeStore(STORE_THEME, next);
    const prefersDark = !window.matchMedia || window.matchMedia('(prefers-color-scheme: dark)').matches;
    const root = document.documentElement;
    root.dataset.theme = next === 'auto' ? (prefersDark ? 'dark' : 'light') : next;
    root.dataset.themeChoice = next;
    const select = $('themeSelect');
    if (select) select.value = next;
  }

  // ---------------------------------------------------------------------------
  // State
  // ---------------------------------------------------------------------------
  const state = {
    backend: DEFAULT_BACKEND,
    session: '',
    taskId: null,
    running: false,
    finished: false,
    submitting: false,
    lastSeq: 0,
    seen: new Set(),
    toolRows: new Map(),
    startedAt: null,
    lastEventAt: null,
    source: 'idle',
    sse: null,
    polling: false,
    stats: null,
    failure: null,
    backendUp: null,
    resultRevealed: false,
    lastTaskText: '',
    steering: false,
    toastTimer: null,
    ticker: null,
    /** The workspace → session tree last read from `/api/agent/sessions`. */
    sessionTree: null,
    /** Serialized tree: a poll that changes nothing must not re-render (focus/scroll churn). */
    sessionTreeSignature: '',
    /** Whether the whole sidebar is collapsed (persisted, see [STORE_SIDEBAR]). */
    sidebarCollapsed: false,
    /** Whether the run body is folded down to its title bar (run-minimal). Default on, so the
        result panel owns the main reading area during and after a run. */
    runMinimal: true,
    /** Folded workspace groups, keyed by group id (persisted with [STORE_SIDEBAR]). */
    sidebarGroups: {},
    /** Groups whose session list is expanded past [SIDEBAR_SESSION_LIMIT], keyed by group id. */
    sidebarExpanded: {},
    /** Whether the floating composer dock is shrunk down to a one-row pill. */
    composerMinimized: false,
    /** The workspace new tasks run in: an absolute directory, or `''` for the per-task default. */
    workspace: '',
    /** True while the current session is brand-new (no backend context yet): only then may
        the composer offer a workspace picker — an existing session keeps its own. */
    sessionNew: false,
    /** The last `model.text` event we saw while running — that's the agent's full natural-language answer. */
    finalModelText: null,
    /** When the task in view ended (the terminal step's time), so its elapsed time is the run's own length. */
    finishedAt: null,
    /** True while the view only replays a task that had already ended when it was opened:
        finishing it must not announce "任务完成" as if the run had just ended. */
    replayingFinished: false,
    /** The instruction of the task in view, as the user wrote it (names the tooltip and the result's task line). */
    taskText: '',
    /** The model-written title of the task in view (`task.titled`), or `''` until it arrives. */
    taskTitle: '',
    /** What the heading shows while the model is still naming the task (the instruction, or a
        placeholder label). Kept so a language switch can re-render the heading. */
    pendingTitle: '',
    /** The group tool calls currently fold under: an intent row, or a plain head when the model stated none. */
    currentGroup: null,
    /** The outcome word of the result on screen (`done` / `failed` / `cancelled`), for late re-renders. */
    resultWord: 'done',
    /** Live answer cards, keyed by questionId: `question.answered`/`expired` disables them. */
    questionCards: new Map(),
    /** Which task the rendered result belongs to, so its heading names that task even while
        the live run keeps its own title (see [titleStateFor]). */
    resultTaskId: null,
    /** When non-null, the result panel is showing a historical task fetched on demand.
        `state.taskId` still points to the active/latest task; this is purely a view override. */
    viewingTaskId: null,
  };

  // ---------------------------------------------------------------------------
  // Tiny Markdown renderer — deliberately small, deliberately safe
  // ---------------------------------------------------------------------------
  /**
   * Render a string containing a tiny subset of Markdown into a DOM tree.
   * No external dependency, no innerHTML injection from outside the string.
   * Handles: headings (#/##/###), unordered lists (dash, star, plus), ordered lists (1.),
   * blockquotes (>), fenced code blocks (```lang), inline code (`code`),
   * bold (double-asterisk / double-underscore), italics (asterisk / underscore), links [text](url),
   * autolinks (bare https?://…), and soft line breaks.
   * Tables (`| a | b |`) render as HTML tables.
   *
   * Returns a DocumentFragment. The caller decides whether to append it.
   */
  function renderMarkdown(src) {
    const frag = document.createDocumentFragment();
    if (!src) return frag;
    const text = String(src);

    // Split into lines, preserving a soft-break signal.
    const lines = text.split(/\r?\n/);
    let i = 0;

    function appendInline(parent, str) {
      // Inline parsing: code, bold, italics, links, autolinks, plain text.
      // We process left→right with a single regex that matches one token at a time.
      const re = /(`[^`]+`)|(\*\*[^*]+\*\*)|(__[^_]+__)|(\*[^*\n]+\*)|(_[^_\n]+_)|(\[[^\]]+\]\([^)]+\))|(https?:\/\/[^\s)]+)/g;
      let last = 0;
      let m;
      while ((m = re.exec(str)) !== null) {
        if (m.index > last) {
          parent.appendChild(document.createTextNode(str.slice(last, m.index)));
        }
        const tok = m[0];
        if (tok.startsWith('`')) {
          const c = el('code', 'md-code', tok.slice(1, -1));
          parent.appendChild(c);
        } else if (tok.startsWith('**') || tok.startsWith('__')) {
          const b = el('strong');
          appendInline(b, tok.slice(2, -2));
          parent.appendChild(b);
        } else if (tok.startsWith('[') && tok.includes('](')) {
          const close = tok.indexOf('](');
          const a = el('a');
          a.textContent = tok.slice(1, close);
          a.href = tok.slice(close + 2, -1);
          a.target = '_blank'; a.rel = 'noopener noreferrer';
          parent.appendChild(a);
        } else if (/^\*[^*]/.test(tok) || /^_[^_]/.test(tok)) {
          const em = el('em');
          appendInline(em, tok.slice(1, -1));
          parent.appendChild(em);
        } else if (/^https?:\/\//.test(tok)) {
          const a = el('a');
          a.textContent = tok; a.href = tok;
          a.target = '_blank'; a.rel = 'noopener noreferrer';
          parent.appendChild(a);
        }
        last = re.lastIndex;
      }
      if (last < str.length) parent.appendChild(document.createTextNode(str.slice(last)));
    }

    function isTableLine(line) {
      // row of | a | b | — and not a header separator line (which contains only | and - and spaces)
      if (!line.trim().startsWith('|')) return false;
      if (!line.trim().endsWith('|')) return false;
      if (/^\|\s*:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)+\|\s*$/.test(line.trim())) return false;
      return true;
    }
    function parseTableRow(line) {
      return line.trim().replace(/^\|/, '').replace(/\|$/, '').split('|').map((c) => c.trim());
    }

    while (i < lines.length) {
      const raw = lines[i];
      const line = raw;

      // Fenced code block
      const fence = line.match(/^```\s*([\w-]*)\s*$/);
      if (fence) {
        const codeLines = [];
        i += 1;
        while (i < lines.length && !/^```\s*$/.test(lines[i])) {
          codeLines.push(lines[i]); i += 1;
        }
        if (i < lines.length) i += 1; // skip closing ```
        const pre = el('pre', 'md-pre');
        const code = el('code', 'md-code-block' + (fence[1] ? ' lang-' + fence[1] : ''));
        code.textContent = codeLines.join('\n');
        pre.appendChild(code);
        frag.appendChild(pre);
        continue;
      }

      // Table: at least 3 consecutive table-ish rows
      if (isTableLine(line) && i + 1 < lines.length && /^\|\s*:?-{2,}/.test(lines[i + 1])) {
        const table = el('table', 'md-table');
        let rowLine = i + 2; // skip header separator row
        const thead = el('thead');
        const tbody = el('tbody');
        const headRow = el('tr');
        parseTableRow(line).forEach((cell) => {
          const th = el('th'); appendInline(th, cell); headRow.appendChild(th);
        });
        thead.appendChild(headRow);
        table.appendChild(thead);
        while (rowLine < lines.length && isTableLine(lines[rowLine])) {
          const tr = el('tr');
          parseTableRow(lines[rowLine]).forEach((cell) => {
            const td = el('td'); appendInline(td, cell); tr.appendChild(td);
          });
          tbody.appendChild(tr); rowLine += 1;
        }
        table.appendChild(tbody);
        frag.appendChild(table);
        i = rowLine;
        continue;
      }

      // Heading: # text
      const h = line.match(/^(#{1,6})\s+(.*)$/);
      if (h) {
        const hn = el('h' + h[1].length, 'md-h');
        appendInline(hn, h[2]);
        frag.appendChild(hn);
        i += 1;
        continue;
      }

      // Blockquote: > text
      if (/^>\s?/.test(line)) {
        const linesInQuote = [];
        while (i < lines.length && /^>\s?/.test(lines[i])) {
          linesInQuote.push(lines[i].replace(/^>\s?/, ''));
          i += 1;
        }
        const bq = el('blockquote', 'md-bq');
        // Recursively render the quoted block — it can contain any markdown.
        const inner = renderMarkdown(linesInQuote.join('\n'));
        bq.appendChild(inner);
        frag.appendChild(bq);
        continue;
      }

      // Unordered list
      if (/^[-*+]\s+/.test(line)) {
        const ul = el('ul', 'md-list');
        while (i < lines.length && /^[-*+]\s+/.test(lines[i])) {
          const li = el('li');
          appendInline(li, lines[i].replace(/^[-*+]\s+/, ''));
          ul.appendChild(li); i += 1;
        }
        frag.appendChild(ul);
        continue;
      }

      // Ordered list
      if (/^\d+\.\s+/.test(line)) {
        const ol = el('ol', 'md-list');
        while (i < lines.length && /^\d+\.\s+/.test(lines[i])) {
          const li = el('li');
          appendInline(li, lines[i].replace(/^\d+\.\s+/, ''));
          ol.appendChild(li); i += 1;
        }
        frag.appendChild(ol);
        continue;
      }

      // Blank line → paragraph break
      if (!line.trim()) { i += 1; continue; }

      // Paragraph: collect consecutive non-blank lines and join with soft break
      const paraLines = [];
      while (i < lines.length && lines[i].trim() && !/^(#{1,6})\s+/.test(lines[i]) && !/^[-*+]\s+/.test(lines[i]) && !/^\d+\.\s+/.test(lines[i]) && !/^>\s?/.test(lines[i]) && !/^```/.test(lines[i])) {
        paraLines.push(lines[i]); i += 1;
      }
      const p = el('p', 'md-p');
      appendInline(p, paraLines.join(' '));
      frag.appendChild(p);
    }

    return frag;
  }

  // ---------------------------------------------------------------------------
  // DOM helpers
  // ---------------------------------------------------------------------------
  const $ = (id) => document.getElementById(id);

  function el(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined && text !== null) node.textContent = String(text);
    return node;
  }

  function clear(node) {
    while (node && node.firstChild) node.removeChild(node.firstChild);
  }

  function show(node, visible) {
    if (!node) return;
    node.classList.toggle('hidden', !visible);
  }

  /**
   * Pin the step log to its newest row and retire the jump button.
   *
   * There is no auto-scroll preference any more: the log follows the run only while the
   * reader is already at the bottom (see `appendRow`), which needs no switch and never
   * yanks the log away from someone reading an earlier step. The pin is a plain `scrollTop`
   * write on purpose: a step stream arrives every few hundred milliseconds, so the log has
   * to land on the newest row before the next step is measured.
   */
  function scrollToBottom() {
    const box = $('steps');
    if (!box) return;
    box.scrollTop = box.scrollHeight;
    show($('jumpBtn'), false);
  }

  function atBottom() {
    const box = $('steps');
    return box.scrollHeight - box.scrollTop - box.clientHeight < 40;
  }

  // ---------------------------------------------------------------------------
  // Layout: the collapsible run panel and the docked composer
  // ---------------------------------------------------------------------------
  /** Collapse the execution log so the result owns the main area.
   *
   *  This toggles a transient `.collapsed` class (e.g. after a task ends). It does **not**
   *  touch the durable minimal-view preference on `<body>` — see `setRunMinimal()` for that.
   */
  function setRunCollapsed(collapsed) {
    const panel = $('runPanel');
    if (!panel) return;
    const next = !!collapsed;
    panel.classList.toggle('collapsed', next);
    const toggle = $('runToggle');
    if (toggle) toggle.setAttribute('aria-expanded', next ? 'false' : 'true');
  }

  /**
   * Toggle the durable minimal-view preference. True = the run panel is a slim title
   * bar, everything else in the main area is for the result. This is what the result
   * panel's "执行过程" button flips; it survives across tasks.
   *
   *  When turning minimal OFF we also clear the transient `.collapsed` class on the run
   *  panel — otherwise a task-ending collapse (setRunCollapsed(true)) would keep the
   *  body hidden even after the user clicks to open it.
   */
  function setRunMinimal(minimal) {
    const next = !!minimal;
    state.runMinimal = next;
    document.body.classList.toggle('run-minimal', next);
    if (!next) setRunCollapsed(false);
  }

  /**
   * Shrink the floating composer dock to a one-row pill (or expand it). The state is
   * persisted so the user's preference survives task transitions; it only visibly takes
   * effect while the body also bears `.composer-docked`.
   */
  function setComposerMinimized(min) {
    const next = !!min;
    state.composerMinimized = next;
    document.body.classList.toggle('composer-minimized', next);
    writeStore(STORE_COMPOSER_MIN, next ? '1' : '0');
    const btn = $('minComposerBtn');
    if (btn) {
      btn.textContent = next ? '▴' : '—';
      btn.title = next ? t('composer.expand.title') : t('composer.min.title');
      btn.setAttribute('aria-label', next ? t('composer.expand.title') : t('composer.min.title'));
    }
    // The floating dock is always visible; minimizing only collapses the examples panel.
    const dockPanel = $('fdExamplesPanel');
    const dockExamplesBtn = $('fdExamples');
    if (dockPanel && !next) {
      dockPanel.classList.add('hidden');
      dockExamplesBtn?.classList.remove('active');
    }
  }

  /** Grow the one textarea to its content, up to a cap, so it stays a small dock. */
  function autoGrow() {
    const input = $('taskInput');
    if (!input) return;
    input.style.height = 'auto';
    input.style.height = Math.min(input.scrollHeight, 168) + 'px';
  }

  /** Single entry point to persist whatever is in the composer right now.
   *  All callers funnel through this so `localStorage` failures are caught in one place. */
  function saveComposerDraft() {
    const input = $('taskInput');
    if (!input) return;
    const text = input.value || '';
    try {
      if (text) localStorage.setItem(STORE_COMPOSER_TEXT, text);
      else localStorage.removeItem(STORE_COMPOSER_TEXT);
    } catch (ignored) { /* private mode / file:// — silently forget */ }
  }

  /** Restore the last draft into the composer (if there is one and it's not empty).
   *  Called once at init. If there was no draft the input stays blank. */
  function restoreComposerDraft() {
    const input = $('taskInput');
    if (!input) return;
    const saved = readStore(STORE_COMPOSER_TEXT);
    if (saved) input.value = saved;
  }

  /** Drop the saved draft — used after the user successfully submits a task. */
  function clearComposerDraft() {
    writeStore(STORE_COMPOSER_TEXT, '');
    try { localStorage.removeItem(STORE_COMPOSER_TEXT); } catch (ignored) { /* noop */ }
  }

  /**
   * Publish the composer's real height as a CSS variable. The page body pads
   * itself by that amount, so the dock never covers the last step or the result.
   */
  function observeComposer() {
    const wrap = $('composerWrap');
    if (!wrap) return;
    const apply = () => {
      const height = Math.ceil(wrap.getBoundingClientRect().height);
      if (height > 0) document.documentElement.style.setProperty('--composer-h', height + 'px');
    };
    apply();
    if (typeof ResizeObserver === 'function') new ResizeObserver(apply).observe(wrap);
    window.addEventListener('resize', apply);
  }

  // ---------------------------------------------------------------------------
  // Formatting helpers
  // ---------------------------------------------------------------------------
  function shorten(text, max) {
    const value = String(text == null ? '' : text).replace(/\s+/g, ' ').trim();
    return value.length > max ? value.slice(0, max - 1) + '…' : value;
  }

  function fmtClock(ms) {
    const date = new Date(ms || Date.now());
    const locale = currentLang() === 'en' ? 'en-US' : 'zh-CN';
    return date.toLocaleTimeString(locale, { hour12: false });
  }

  function fmtDuration(ms) {
    const seconds = Math.max(0, Math.round(ms / 1000));
    if (seconds < 60) return t('duration.sec_fmt', { sec: seconds });
    const minutes = Math.floor(seconds / 60);
    const rest = seconds % 60;
    return t('duration.min_sec_fmt', { min: minutes, sec: String(rest).padStart(2, '0') });
  }

  /** 实时计时：0.1 秒跳动，给进度区增加动态感。超过 10 分钟后回落为整秒。 */
  function fmtElapsedLive(ms) {
    const total = Math.max(0, ms);
    const totalSec = total / 1000;
    if (totalSec < 60) return t('duration.sec_fmt', { sec: totalSec.toFixed(1) });
    const minutes = Math.floor(totalSec / 60);
    const rest = totalSec - minutes * 60;
    if (minutes < 10) return t('duration.min_sec_fmt', { min: minutes, sec: rest.toFixed(1).padStart(4, '0') });
    // 超过 10 分钟，整秒足够
    const restInt = Math.round(rest);
    return t('duration.min_sec_fmt', { min: minutes, sec: String(restInt).padStart(2, '0') });
  }

  function fmtTokens(n) {
    if (!n) return '0';
    if (n >= 1e6) return (n / 1e6).toFixed(1) + 'M';
    if (n >= 1e3) return (n / 1e3).toFixed(n >= 1e5 ? 0 : 1) + 'k';
    return String(n);
  }
  /** Short count of characters, e.g. 1423 → "1.4k" — human-friendly fold label. */
  function fmtChars(text) { return fmtTokens(String(text || '').length); }

  /** A pill-shaped stat chip as used in resultStats and timings. */
  function buildStatChip(value, label) {
    const chip = el('span', 'stat-chip');
    chip.appendChild(el('b', '', value));
    chip.appendChild(document.createTextNode(label));
    return chip;
  }

  function fmtMs(ms) {
    const value = Number(ms) || 0;
    if (value < 1000) return value + 'ms';
    if (value < 60000) return (value / 1000).toFixed(1) + 's';
    return fmtDuration(value);
  }

  function statusText(word) {
    switch (word) {
      case 'queued': return t('status.queued');
      case 'running': return t('status.running');
      case 'done': return t('status.done');
      case 'failed': return t('status.failed');
      case 'cancelled': return t('status.cancelled');
      case 'notfound': return t('status.notfound');
      case 'unknown': return t('status.unknown');
      default: return t('status.idle');
    }
  }

  function setRunPill(word) {
    const pill = $('runPill');
    const cls = {
      queued: 'pill warn pulse', running: 'pill busy pulse', done: 'pill ok',
      failed: 'pill err', cancelled: 'pill warn', notfound: 'pill warn', idle: 'pill idle',
    }[word] || 'pill warn';
    pill.className = cls;
    pill.textContent = word === 'idle' ? t('run.idle') : statusText(word);
  }

  function setLiveNote(text, isError) {
    const note = $('liveNote');
    note.textContent = text || '';
    note.classList.toggle('err', !!isError);
  }

  // ---------------------------------------------------------------------------
  // Task title: the model's short name for the run
  // ---------------------------------------------------------------------------
  /**
   * Name the run in the task panel.
   *
   * The backend asks the model for a short title right after the task starts and
   * publishes it as a `task.titled` step (later also as `title` on the status envelope).
   * Until it arrives the panel shows the instruction, cut to one line, so the heading is
   * never blank. The title is kept for the life of the view: it also names the result
   * card and the tab.
   */
  function setTaskTitle(title) {
    const text = shorten(title, 80);
    if (!text) return;
    state.taskTitle = text;
    state.pendingTitle = '';
    const node = $('runTitle');
    node.textContent = text;
    node.classList.remove('pending', 'idle');
    node.title = state.taskText || text;
    document.title = text + ' · Browser4';
    // A short task can finish before its title does: the result is already on screen.
    if (!$('resultCard').classList.contains('hidden')) renderResultHeading(state.resultWord, state.resultTaskId);
  }

  /** The instruction stands in for the title while the model is still naming the task. */
  function showPendingTitle(instruction) {
    state.taskTitle = '';
    state.pendingTitle = instruction || '';
    const node = $('runTitle');
    node.textContent = shorten(instruction, 80) || t('running');
    node.classList.remove('idle');
    node.classList.add('pending');
    node.title = instruction || '';
    document.title = t('page.title');
  }

  /**
   * Remember what the task in view was asked to do.
   *
   * `task.started` carries the instruction, so a view that attached late (a `?task=` link)
   * learns it from the replayed log even when the session tree that would have named it
   * first is still loading. It is what the heading's tooltip and the result's "任务：…"
   * line show under the model's title.
   */
  function noteTaskText(text) {
    const value = String(text || '').trim();
    if (!value || state.taskText) return;
    state.taskText = value;
    $('runTitle').title = value;
    if (state.taskTitle && !$('resultCard').classList.contains('hidden')) renderResultHeading(state.resultWord, state.resultTaskId);
  }

  function resetTaskTitle() {
    state.taskTitle = '';
    state.pendingTitle = '';
    state.taskText = '';
    const node = $('runTitle');
    node.textContent = t('run.no_task');
    node.classList.remove('pending');
    node.classList.add('idle');
    node.title = '';
    document.title = t('page.title');
  }

  /**
   * Re-render the run heading from state after the dictionary changed.
   *
   * `#runTitle` carries `data-i18n="run.no_task"` for its first paint, so the static i18n
   * pass would otherwise paint "no task yet" over a task that is in view.
   */
  function refreshTaskHeading() {
    if (state.taskTitle) setTaskTitle(state.taskTitle);
    else if (state.pendingTitle) showPendingTitle(state.pendingTitle);
    else resetTaskTitle();
  }

  /** A file-name-safe form of the task title, for the downloaded report. */
  function fileSafeTitle() {
    return state.taskTitle
      .replace(/[\\/:*?"<>|\r\n]+/g, '-').replace(/\s+/g, '-').replace(/^-+|-+$/g, '')
      .slice(0, 48);
  }

  /** Pick the session whose tasks the dot rail should show right now. */
  function getActiveSession() {
    const groups = (state.sessionTree && state.sessionTree.workspaces) || [];
    for (const group of groups) {
      for (const session of group.sessions || []) {
        if (session.sessionId === state.session) return session;
      }
    }
    return null;
  }

  /** Rebuild the floating dot rail that sits just outside the sidebar. One dot per
   *  task in the active session; the current `state.taskId` gets the active class. */
  function renderTaskNav() {
    const nav = $('taskNav');
    if (!nav) return;
    clear(nav);
    const session = getActiveSession();
    const tasks = (session && session.tasks) || [];
    if (!state.session || tasks.length < 2) { show(nav, false); return; }
    show(nav, true);
    // The dot rail mirrors the session tree order. Most-recent-first matches how the
    // sidebar labels the session (it walks from newest back to find a titled task).
    const ordered = tasks.slice().sort((a, b) => {
      const ta = a.lastActivity || 0, tb = b.lastActivity || 0;
      if (ta !== tb) return tb - ta;
      return String(b.id).localeCompare(String(a.id));
    });
    ordered.forEach((task) => {
      const dot = el('button', 'dot');
      dot.type = 'button';
      dot.dataset.taskId = task.id;
      const activeTaskId = state.viewingTaskId || state.taskId;
      if (task.id === activeTaskId) dot.classList.add('active');
      const tip = el('span', 'tip', shorten(task.title || task.instruction || task.id, 60));
      dot.appendChild(tip);
      dot.addEventListener('click', () => jumpToTask(task.id));
      nav.appendChild(dot);
    });
  }

  /** Swap the result panel to show a historical task from this session. We fetch its
   *  result + stats through the same endpoints the live run uses, and render them.
   *  The composer does not dock for a pure result swap — this is a read-only view. */
  async function jumpToTask(taskId) {
    const alreadyViewing = state.viewingTaskId || state.taskId;
    if (!taskId || taskId === alreadyViewing) return;
    const prevRunning = state.running;
    // Freeze the live run while viewing history, so an arriving model event
    // does not clobber the historical result we're about to show.
    state.running = false;
    try {
      const result = await apiJson('/api/commands/' + enc(taskId) + '/result?sessionId=' + enc(state.session), {}, 10000);
      if (result) {
        state.viewingTaskId = taskId;
        const task = findKnownTask(taskId);
        const status = task ? { statusCode: 200, isDone: true } : null;
        state.failure = null;
        renderResult(result, status, taskId);
        void renderTaskNav();
        scrollTo({ top: 0, behavior: 'smooth' });
      } else {
        toast(t('error.task_no_result'), 'warn');
      }
    } catch (error) {
      toast(t('error.task_jump_failed') + friendlyError(error), 'err');
    } finally {
      // Only ever restore running state — state.taskId still tracks the active task
      // throughout (we never repointed it), so restoring running lets the live follow
      // resume on the real task id.
      state.running = prevRunning;
      void renderTaskNav();
    }
  }

  /** The task as the session tree knows it (instruction and title), when it is listed. */
  function findKnownTask(taskId) {
    const groups = (state.sessionTree && state.sessionTree.workspaces) || [];
    for (const group of groups) {
      for (const session of group.sessions || []) {
        const task = (session.tasks || []).find((item) => item.id === taskId);
        if (task) return task;
      }
    }
    return null;
  }

  /**
   * How this task's steps are arriving. The badge stays visible after the run so
   * "the stream fell back to polling" is a fact the user can still see, instead of
   * a transient note the next step overwrites.
   */
  function setSourceBadge(kind) {
    const badgeNode = $('sourceBadge');
    if (kind === 'sse') {
      badgeNode.className = 'badge info';
      badgeNode.textContent = t('source.sse');
      badgeNode.title = t('source.sse.title');
    } else if (kind === 'poll') {
      badgeNode.className = 'badge';
      badgeNode.textContent = t('source.poll');
      badgeNode.title = t('source.poll.title');
    } else {
      badgeNode.className = 'badge info hidden';
      badgeNode.textContent = '';
      badgeNode.title = '';
    }
  }

  function toast(message, kind) {
    const node = $('toast');
    node.textContent = message;
    node.className = 'show ' + (kind || '');
    clearTimeout(state.toastTimer);
    state.toastTimer = setTimeout(() => { node.className = ''; }, 4200);
  }

  async function copyText(text) {
    if (!text) return false;
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch (ignored) { /* fall through to the legacy path */ }
    try {
      const area = el('textarea');
      area.value = text;
      area.style.position = 'fixed';
      area.style.opacity = '0';
      document.body.appendChild(area);
      area.select();
      const ok = document.execCommand('copy');
      area.remove();
      return ok;
    } catch (ignored) {
      return false;
    }
  }

  /** The text of one rendered result block, without its heading (which is exported as a title). */
  function sectionText(sectionNode) {
    return Array.from(sectionNode.children)
      .filter((child) => child.tagName !== 'H3' && !child.classList.contains('alert-title'))
      .map((child) => child.textContent.trim())
      .filter(Boolean)
      .join('\n');
  }

  /** Gather the currently rendered result into a Markdown document the caller can save. */
  function buildResultMarkdown() {
    const card = $('resultCard');
    if (!card || card.classList.contains('hidden')) return '';
    const parts = [];
    const badgeText = (($('resultBadge') || {}).textContent || '').trim();
    const title = (($('resultTitle') || {}).textContent || '').trim();
    if (title) parts.push('# ' + title + (badgeText ? ' — ' + badgeText : '') + '\n');
    const stats = $('resultStats');
    if (stats) {
      const chips = stats.querySelectorAll('.stat-chip');
      if (chips.length) {
        parts.push('\n' + t('export.stats_line') + Array.from(chips).map((c) => c.textContent.trim()).join(' · ') + '\n');
      }
    }
    const body = $('resultBody');
    if (body) {
      body.querySelectorAll('.result-section, .alert').forEach((block) => {
        const heading = block.querySelector('h3, .alert-title');
        const headingText = heading ? heading.textContent.trim() : '';
        const content = sectionText(block);
        if (headingText && content) parts.push('\n## ' + headingText + '\n\n' + content + '\n');
      });
    }
    return parts.join('\n');
  }

  /** Dump the rendered result as plain text — same structure as Markdown but without formatting. */
  function buildResultPlainText() {
    const card = $('resultCard');
    if (!card || card.classList.contains('hidden')) return '';
    const out = [];
    const badgeText = (($('resultBadge') || {}).textContent || '').trim();
    const title = (($('resultTitle') || {}).textContent || '').trim();
    const chips = ($('resultStats') || {}).querySelectorAll ? Array.from($('resultStats').querySelectorAll('.stat-chip')).map((c) => c.textContent.trim()) : [];
    out.push((title ? title + ' · ' : '') + t('export.result_prefix') + badgeText);
    if (chips.length) out.push(t('export.stats_prefix') + chips.join(' · '));
    const body = $('resultBody');
    if (body) {
      body.querySelectorAll('.result-section, .alert').forEach((block) => {
        const heading = block.querySelector('h3, .alert-title');
        const headingText = heading ? heading.textContent.trim() : '';
        const content = sectionText(block);
        if (headingText && content) out.push('\n—— ' + headingText + ' ——\n' + content);
      });
    }
    return out.join('\n');
  }

  /** Trigger a download of `content` as `filename` (uses Blob + a-tags, no external lib). */
  function downloadBlob(content, filename, mime) {
    const blob = new Blob([content], { type: mime || 'text/plain;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = el('a');
    a.href = url; a.download = filename; a.style.display = 'none';
    document.body.appendChild(a); a.click();
    setTimeout(() => { a.remove(); URL.revokeObjectURL(url); }, 500);
  }

  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const enc = (value) => encodeURIComponent(String(value || ''));

  // ---------------------------------------------------------------------------
  // HTTP helpers
  // ---------------------------------------------------------------------------
  class ApiError extends Error {
    constructor(status, body) {
      super(extractMessage(body) || ('HTTP ' + status));
      this.name = 'ApiError';
      this.status = status;
      this.body = body;
    }
  }

  function extractMessage(body) {
    if (!body) return '';
    if (typeof body === 'string') return body.slice(0, 600);
    const candidate = body.message || body.error || body.detail || body.title;
    return candidate ? String(candidate).slice(0, 600) : '';
  }

  function apiUrl(path) {
    const base = state.backend.replace(/\/+$/, '');
    return base + path;
  }

  async function apiFetch(path, options, timeoutMs) {
    const controller = new AbortController();
    const limit = timeoutMs || 20000;
    const timer = setTimeout(() => controller.abort(), limit);
    try {
      return await fetch(apiUrl(path), Object.assign({ cache: 'no-store', signal: controller.signal }, options || {}));
    } finally {
      clearTimeout(timer);
    }
  }

  async function apiJson(path, options, timeoutMs) {
    const response = await apiFetch(path, options, timeoutMs);
    const text = await response.text();
    let body = null;
    if (text) {
      try { body = JSON.parse(text); } catch (ignored) { body = text; }
    }
    if (!response.ok) throw new ApiError(response.status, body);
    return body;
  }

  function friendlyError(error) {
    if (!error) return t('error.unknown');
    if (error.name === 'AbortError') return t('error.timeout');
    if (error instanceof ApiError) return 'HTTP ' + error.status + ' · ' + error.message;
    if (error.message && /Failed to fetch|NetworkError|Load failed/i.test(error.message)) {
      return t('error.no_backend') + state.backend;
    }
    return error.message || String(error);
  }

  // ---------------------------------------------------------------------------
  // URLs
  // ---------------------------------------------------------------------------
  const statusPath = () => '/api/commands/' + enc(state.taskId) + '/status?sessionId=' + enc(state.session);
  const resultPath = () => '/api/commands/' + enc(state.taskId) + '/result?sessionId=' + enc(state.session);
  const statsPath = () => '/api/commands/' + enc(state.taskId) + '/stats?sessionId=' + enc(state.session);
  const inputPath = () => '/api/commands/' + enc(state.taskId) + '/input';
  const answerPath = () => '/api/commands/' + enc(state.taskId) + '/answer';
  const cancelPath = () => '/api/commands/' + enc(state.taskId) + '/cancel';
  const eventsPath = (after) => '/api/commands/' + enc(state.taskId) + '/events?after=' + after +
    '&limit=200&sessionId=' + enc(state.session);
  const streamPath = () => '/api/commands/' + enc(state.taskId) + '/events/stream' +
    '?limit=200&sessionId=' + enc(state.session);

  function syncUrl() {
    if (!history.replaceState) return;
    try {
      const params = new URLSearchParams(location.search);
      if (state.session) params.set('session', state.session);
      if (state.taskId) params.set('task', state.taskId); else params.delete('task');
      const sameOrigin = SAME_ORIGIN && state.backend === location.origin;
      if (sameOrigin || state.backend === DEFAULT_BACKEND) params.delete('backend');
      else params.set('backend', state.backend);
      const query = params.toString();
      history.replaceState(null, '', location.pathname + (query ? '?' + query : ''));
    } catch (ignored) {
      // A file:// document can refuse history writes; the page still works, only
      // the refresh-restores-the-task convenience is lost.
    }
  }

  function applyBackendLinks() {
    $('linkStatus').href = apiUrl('/status.html');
    $('linkPages').href = apiUrl('/pages.html');
    const systemConfig = $('linkSystemConfig');
    if (systemConfig) systemConfig.href = apiUrl('/config.html');
    const skills = $('linkSkills');
    if (skills) skills.href = apiUrl('/skills.html');
  }

  // ---------------------------------------------------------------------------
  // Backend probe
  // ---------------------------------------------------------------------------
  function setBackendPill(up, detail) {
    const pill = $('backendPill');
    if (!pill) return;
    if (up === true) {
      pill.className = 'pill ok';
      pill.textContent = t('backend.connected');
      pill.title = state.backend;
    } else if (up === false) {
      pill.className = 'pill err';
      pill.textContent = t('backend.disconnected');
      pill.title = detail || state.backend;
    } else {
      pill.className = 'pill idle pulse';
      pill.textContent = t('backend.checking');
      pill.title = state.backend;
    }
  }

  async function probeBackend(quiet) {
    // Always show the "checking…" state — quiet only suppresses extra toasts.
    setBackendPill(null);
    try {
      // Any answer from /api/commands proves the backend is up: an unknown id is a 404.
      const response = await apiFetch('/api/commands/probe-' + Date.now() + '/status?sessionId=' + enc(state.session), {}, 5000);
      const up = response.status === 404 || response.ok;
      state.backendUp = up;
      setBackendPill(up, 'HTTP ' + response.status);
      show($('backendBanner'), !up);
      $('backendBannerUrl').textContent = state.backend;
      return up;
    } catch (error) {
      state.backendUp = false;
      setBackendPill(false, friendlyError(error));
      show($('backendBanner'), true);
      $('backendBannerUrl').textContent = state.backend;
      hideBrowserInfo();
      return false;
    }
  }

  // ---------------------------------------------------------------------------
  // Step rendering
  // ---------------------------------------------------------------------------
  function hideEmptyState() {
    const empty = $('stepsEmpty');
    if (empty) empty.remove();
  }

  function trimSteps() {
    const box = $('steps');
    while (box.children.length > 1200) box.removeChild(box.firstChild);
  }

  /**
   * Append one row to the log and keep the log pinned to it while the reader is following.
   *
   * The "is the reader at the bottom?" measurement has to happen **before** the row is in
   * the DOM: appending a tall card (an intent, a tool output) pushes the bottom away by
   * itself, so measuring afterwards would read as "the reader scrolled up" every time and
   * leave the log one card behind. Scrolling up means the jump button appears instead, and
   * the log stays exactly where it was put.
   */
  function appendRow(row) {
    const following = atBottom();
    $('steps').appendChild(row);
    hideEmptyState();
    trimSteps();
    if (following) scrollToBottom();
    else show($('jumpBtn'), true);
    state.lastEventAt = Date.now();
    updateStepCount();
  }

  /**
   * The step counter follows what the default view shows: the narrative rows (intents,
   * lifecycle, the model's prose). Tool rows and the fold heads are not steps of their own
   * — their number is on each card's fold — and tech rows are hidden unless asked for.
   */
  function updateStepCount() {
    const count = $('steps').querySelectorAll('.step:not(.divider):not(.tech):not(.step-tool):not(.step-group)').length;
    $('stepCount').textContent = count ? t('step.count', {count}) : '';
  }

  function addRow(options) {
    const row = el('div', 'step ' + (options.cls || '') + (options.tech ? ' tech' : ''));
    row.appendChild(el('div', 'step-icon', options.icon || '•'));
    const content = el('div', 'step-content');
    const top = el('div', 'step-top');
    const name = el('span', 'step-name' + (options.mono ? ' mono' : ''), options.title || '');
    top.appendChild(name);
    let badges = null;
    if (options.badges && options.badges.length) {
      badges = el('span', 'step-badges');
      options.badges.forEach((badge) => badges.appendChild(badge));
      top.appendChild(badges);
    }
    content.appendChild(top);
    if (options.detail) content.appendChild(el('div', 'step-detail mono', options.detail));
    row.appendChild(content);
    row.appendChild(el('time', 'step-time mono', fmtClock(options.timeMs)));
    appendRow(row);
    return { row, top, content, badges };
  }

  function badge(text, kind) {
    return el('span', 'badge ' + (kind || ''), text);
  }

  /** A landmark in the log. `tech` ones (round dividers) are never displayed. */
  function addDivider(text, tech) {
    appendRow(el('div', 'step divider' + (tech ? ' tech' : ''), text));
  }

  // ---------------------------------------------------------------------------
  // Intent-first reading of the log: tool calls fold under the intent they serve
  // ---------------------------------------------------------------------------
  /**
   * Each `model.intent` row is the head of a group, and the tool calls that follow belong
   * to it until the model states a new intent, answers in prose (`model.text`), a new round
   * starts or the task ends. With tool calls off (the default) the log therefore reads as
   * the model's plan — one card per "next I will …" — and each card's fold shows what that
   * step actually ran; the 工具调用 switch still unfolds every call at once.
   *
   * Tool calls that arrive with no intent above them (the intent switch is off, or the
   * model skipped the line) fold under a plain-headed group instead, so no row is ever
   * unreachable.
   */
  function openGroup(options) {
    const group = { head: options.head, foot: options.foot, stateBadge: options.stateBadge || null, rows: [], open: false, toggle: null };
    state.currentGroup = group;
    return group;
  }

  /** Retire the group in progress: its card dims and, for an intent, reports how it ended. */
  function closeCurrentGroup(word) {
    const group = state.currentGroup;
    if (!group) return;
    state.currentGroup = null;
    group.head.classList.remove('current');
    group.head.classList.add('done');
    if (!group.stateBadge) return;
    const ended = { done: [t('finished.done'), 'ok'], failed: [t('finished.notdone'), 'err'], cancelled: [t('finished.notdone'), 'warn'] }[word || 'done'];
    group.stateBadge.className = 'badge ' + ended[1];
    group.stateBadge.textContent = ended[0];
  }

  /** A fold for tool calls that have no intent to sit under. */
  function openPlainGroup(timeMs) {
    const parts = addRow({ icon: '🔧', title: t('step.group.tool.title'), timeMs, cls: 'step-group' });
    const foot = el('div', 'group-foot');
    parts.content.appendChild(foot);
    return openGroup({ head: parts.row, foot });
  }

  function refreshGroup(group) {
    if (!group.toggle) return;
    group.toggle.textContent = (group.open ? '▾ ' : '▸ ') + t('step.group.tool.count', { count: group.rows.length });
    group.toggle.setAttribute('aria-expanded', group.open ? 'true' : 'false');
  }

  function setGroupOpen(group, open) {
    group.open = !!open;
    group.rows.forEach((row) => row.classList.toggle('group-open', group.open));
    refreshGroup(group);
  }

  function attachToGroup(group, row) {
    group.rows.push(row);
    if (!group.toggle) {
      group.toggle = el('button', 'group-toggle');
      group.toggle.type = 'button';
      group.toggle.addEventListener('click', () => setGroupOpen(group, !group.open));
      group.foot.appendChild(group.toggle);
    }
    row.classList.toggle('group-open', group.open);
    refreshGroup(group);
  }

  function toolKey(ev) {
    return ev.callId || ('seq:' + ev.seq);
  }

  function renderToolCall(ev) {
    const tool = ev.tool || 'tool';
    // The head goes in first, so the fold precedes the rows it unfolds.
    const group = state.currentGroup || openPlainGroup(ev.epochMillis || Date.now());
    const running = badge(t('step.badge.running'), 'busy');
    const parts = addRow({
      icon: '🔧', title: tool, mono: true, badges: [running],
      detail: ev.arguments ? shorten(ev.arguments, 260) : '',
      timeMs: ev.epochMillis, cls: 'step-tool',
    });
    attachToGroup(group, parts.row);
    state.toolRows.set(toolKey(ev), {
      row: parts.row, content: parts.content, badges: parts.badges,
      running, tool, seq: ev.seq,
    });
    if (state.toolRows.size > 400) {
      const oldest = state.toolRows.keys().next().value;
      state.toolRows.delete(oldest);
    }
  }

  function renderToolResult(ev) {
    let matchedKey = null;
    let entry = null;
    if (ev.callId && state.toolRows.has(ev.callId)) {
      matchedKey = ev.callId;
      entry = state.toolRows.get(ev.callId);
    }
    if (!entry) {
      // Pair by tool name with the oldest unmatched call (old backends had no callId).
      for (const [key, candidate] of state.toolRows.entries()) {
        if (candidate.tool === ev.tool && candidate.running) {
          matchedKey = key;
          entry = candidate;
          break;
        }
      }
    }
    if (!entry) {
      const group = state.currentGroup || openPlainGroup(ev.epochMillis || Date.now());
      entry = addRow({
        icon: '🔧', title: t('step.tool.result', { tool: ev.tool || 'tool' }), mono: true,
        badges: [badge(ev.ok === false ? t('step.badge.failed') : t('step.badge.done'), ev.ok === false ? 'err' : 'ok')],
        detail: shorten(ev.text || '', 260), timeMs: ev.epochMillis, cls: 'step-tool',
      });
      attachToGroup(group, entry.row);
    } else {
      if (entry.running && entry.running.parentNode) entry.running.remove();
      if (entry.badges) {
        entry.badges.appendChild(badge(ev.ok === false ? t('step.badge.failed') : t('step.badge.done'), ev.ok === false ? 'err' : 'ok'));
        if (typeof ev.durationMs === 'number') {
          entry.badges.appendChild(badge(fmtMs(ev.durationMs), 'info'));
        }
      }
      entry.row.classList.add(ev.ok === false ? 'bad' : 'good');
      entry.running = null;
      state.toolRows.delete(matchedKey);
      if (ev.text) entry.content.appendChild(outputDetails(ev.text));
      if (ev.errorCode) entry.content.appendChild(el('div', 'step-detail', t('step.details.error_code') + ev.errorCode));
    }
  }

  function outputDetails(text) {
    const value = String(text || '');
    const details = el('details', 'more');
    details.appendChild(el('summary', '', t('step.details.tool_output', { count: value.length })));
    details.appendChild(el('pre', '', value.length > 20000 ? value.slice(0, 20000) + '\n' + t('step.details.truncated') : value));
    return details;
  }

  /**
   * One-line digest of the latest `model.intent`, living in the run head so the operator
   * sees what is about to happen without opening the body. Hidden until the first intent
   * arrives (and cleared by resetTask()).
   *
   * Called from two places: renderIntent() pushes new text, and resetTask() clears it.
   */
  function updateRunIntentLine(text) {
    const line = $('runIntentLine');
    if (!line) return;
    if (!text) {
      line.classList.add('hidden');
      line.textContent = '';
      line.removeAttribute('title');
      return;
    }
    // The pill reads "Next: …" so a glance says what it is — no room for a label.
    const digest = t('step.intent.digest', { text: String(text).trim().slice(0, 140) });
    line.textContent = digest;
    line.title = digest;
    line.classList.remove('hidden');
  }

  /** The purpose the model stated with its tool calls ("what happens next, and why").
   *
   * In the default view this card IS the step: the tool calls it announces fold under it
   * (see `openGroup`). A separate row from 模型的思路 on purpose: this one belongs to the
   * step that follows it, so it is usually a short sentence. It is not clamped when short,
   * but a model that writes its whole closing answer next to a tool call produces a long
   * one — that is folded to six lines with an expand button, like any other long text.
   * `/intent` in the terminal and this row are the same event (`model.intent`).
   */
  function renderIntent(ev) {
    const text = String(ev.text || '').trim();
    if (!text) return;
    closeCurrentGroup();
    const stateBadge = badge(t('step.badge.in_progress'), 'busy');
    const parts = addRow({
      icon: '🧭', title: t('step.intent.title'), timeMs: ev.epochMillis, cls: 'step-intent current', badges: [stateBadge],
    });
    const body = el('div', 'step-text' + (text.length > 320 ? ' clamped' : ''), text);
    parts.content.appendChild(body);
    if (text.length > 320) {
      const toggle = el('button', 'linkbtn', t('step.toggle.expand'));
      toggle.type = 'button';
      toggle.addEventListener('click', () => {
        const clamped = body.classList.toggle('clamped');
        toggle.textContent = clamped ? t('step.toggle.expand') : t('step.toggle.collapse');
      });
      parts.content.appendChild(toggle);
    }
    const foot = el('div', 'group-foot');
    parts.content.appendChild(foot);
    openGroup({ head: parts.row, foot, stateBadge });
    // The run-head digest only cares about the *latest* intent, not the full log.
    updateRunIntentLine(text);
  }

  function renderModelText(ev) {
    const text = String(ev.text || '').trim();
    if (!text) return;
    // Prose ends the step: whatever runs after it belongs to a new one.
    closeCurrentGroup();
    // The most recent model.text event is the agent's natural-language answer,
    // including the final one. We stash it so renderResult can surface it after
    // the collapse — runPanel collapses but the answer still needs to be readable.
    state.finalModelText = text;
    const parts = addRow({ icon: '💬', title: t('step.model_thinking'), timeMs: ev.epochMillis });
    const body = el('div', 'step-text' + (text.length > 320 ? ' clamped' : ''), text);
    parts.content.appendChild(body);
    if (text.length > 320) {
      const toggle = el('button', 'linkbtn', t('step.toggle.expand'));
      toggle.addEventListener('click', () => {
        const clamped = body.classList.toggle('clamped');
        toggle.textContent = clamped ? t('step.toggle.expand') : t('step.toggle.collapse');
      });
      parts.content.appendChild(toggle);
    }
  }

  function renderSteer(ev) {
    const mine = ev.type === 'steer' || ev.type === 'follow_up';
    addRow({
      icon: mine ? '✍️' : '⚠️',
      title: mine
        ? (ev.type === 'follow_up' ? t('step.followup.effective_you') : t('step.followup.effective_interrupt'))
        : t('step.followup.not_delivered'),
      detail: ev.text || '',
      cls: 'mine',
      timeMs: ev.epochMillis,
    });
  }

  function renderAccess(ev) {
    const detail = ev.detail || {};
    const what = detail.effect || detail.target || t('step.auth.action');
    const text = t('step.auth.pending') + what +
      (detail.requestId ? t('step.auth.request', { id: detail.requestId }) : '') +
      (detail.reason ? t('step.auth.reason', { reason: detail.reason }) : '') +
      t('step.auth.guidance');
    addRow({ icon: '🔐', title: t('step.auth.requested'), detail: text, cls: 'bad', timeMs: ev.epochMillis });
  }

  /**
   * A `system.askUser` question: a card the operator can answer in place.
   *
   * The status word stays `running` while the agent waits, so this card is the only thing
   * on the page that says the run is blocked on the operator. The answer goes straight to
   * `POST /api/commands/{id}/answer`, not through the composer: a steer would be delivered
   * after the blocking tool returns, which is exactly too late.
   */
  function renderQuestion(ev) {
    const detail = ev.detail || {};
    const questionId = detail.questionId || '';
    // The status envelope can seed the card before the replay reaches `question.asked`
    // (a compacted log), and the replay itself may reach it twice: one card per question.
    if (questionId && state.questionCards.has(questionId)) return;
    const question = detail.question || ev.text || '';
    const options = Array.isArray(detail.options) ? detail.options : [];
    const allowFreeText = detail.allowFreeText !== false;
    const parts = addRow({
      icon: '❓',
      title: t('step.question.title'),
      detail: shorten(question, 600),
      cls: 'bad',
      timeMs: ev.epochMillis,
    });
    const card = el('div', 'question-card');
    const status = el('div', 'question-status');
    const buttons = [];
    const input = el('input', 'question-input');
    input.type = 'text';
    input.placeholder = allowFreeText
      ? t('step.question.placeholder')
      : t('step.question.placeholder_choice');
    if (!allowFreeText) input.style.display = 'none';

    const submit = async (answer) => {
      const text = (answer != null ? answer : input.value).trim();
      if (!text) return;
      try {
        const reply = await apiJson(answerPath(), {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ questionId, text }),
        }, 20000);
        if (reply && reply.answered) {
          status.textContent = '';
        } else {
          status.textContent = t('step.question.not_delivered', {
            reason: (reply && reply.reason) || '',
          });
        }
      } catch (error) {
        status.textContent = t('step.question.not_delivered', { reason: friendlyError(error) });
      }
    };

    if (options.length) {
      const choices = el('div', 'question-options');
      options.forEach((option) => {
        const choice = el('button', 'btn question-option', option);
        choice.addEventListener('click', () => { void submit(option); });
        buttons.push(choice);
        choices.appendChild(choice);
      });
      card.appendChild(choices);
    }

    const entry = el('div', 'question-entry');
    entry.appendChild(input);
    const send = el('button', 'btn primary', t('step.question.send'));
    send.addEventListener('click', () => { void submit(); });
    buttons.push(send);
    entry.appendChild(send);
    if (!allowFreeText) entry.style.display = 'none';
    input.addEventListener('keydown', (event) => {
      if (event.key === 'Enter') {
        event.preventDefault();
        void submit();
      }
    });
    card.appendChild(entry);
    card.appendChild(status);
    parts.content.appendChild(card);
    if (questionId) state.questionCards.set(questionId, { card, input, buttons, status });
  }

  /** Disable the answer card once its question was answered or expired. */
  function resolveQuestionCard(ev, answered) {
    const detail = ev.detail || {};
    const questionId = detail.questionId || '';
    const card = state.questionCards.get(questionId);
    if (!card) return;
    state.questionCards.delete(questionId);
    card.card.classList.add('resolved');
    card.input.disabled = true;
    card.buttons.forEach((button) => { button.disabled = true; });
    card.status.textContent = answered
      ? t('step.question.answered', { answer: detail.answer || '' })
      : t('step.question.expired', { reason: detail.reason || '' });
  }

  function renderGoal(ev) {
    const detail = ev.detail || {};
    const text = detail.text || ev.text || '';
    if (!text) return;
    addRow({
      icon: '🎯', title: t('step.goal.title'),
      detail: shorten(text, 600), timeMs: ev.epochMillis,
    });
  }

  function renderPlan(ev) {
    const detail = ev.detail || {};
    const steps = detail.steps != null ? detail.steps : '?';
    const done = detail.done != null ? detail.done : '?';
    const pending = detail.pending != null ? detail.pending : '?';
    addRow({
      icon: '🗺️',
      title: t('step.plan.progress', { done, steps }) + (pending ? t('step.plan.pending', { count: pending }) : ''),
      timeMs: ev.epochMillis, tech: true,
    });
  }

  function renderUsage(ev) {
    const tokens = ev.totalTokens != null ? ev.totalTokens : ((ev.inputTokens || 0) + (ev.outputTokens || 0));
    addRow({
      icon: '🪙', title: t('step.usage.round', { turn: ev.turn != null ? ev.turn : '?', tokens: fmtTokens(tokens) }),
      timeMs: ev.epochMillis, tech: true,
    });
  }

  function renderDecision(ev) {
    const detail = ev.detail || {};
    const text = ev.text ? shorten(ev.text, 160) : '';
    const parts = addRow({
      icon: '🧭', title: ev.type + (text ? ' · ' + text : ''),
      timeMs: ev.epochMillis, tech: true,
    });
    if (Object.keys(detail).length) {
      const details = el('details', 'more');
      details.appendChild(el('summary', '', t('step.details.structured')));
      details.appendChild(el('pre', '', JSON.stringify(detail, null, 2)));
      parts.content.appendChild(details);
    }
  }

  function renderLifecycle(ev) {
    // The first steps say what the task was asked to do, the last ones when it ended —
    // both matter to a view that attached late (see `noteTaskText` and `finishTask`).
    if (ev.type === 'task.created' || ev.type === 'task.started') noteTaskText(ev.text);
    if (ev.epochMillis && (ev.type === 'task.done' || ev.type === 'task.failed' || ev.type === 'task.cancelled')) {
      state.finishedAt = ev.epochMillis;
    }
    switch (ev.type) {
      case 'task.created':
        setRunPill('queued');
        addRow({ icon: '📥', title: t('step.lifecycle.created'), timeMs: ev.epochMillis, cls: 'lifecycle' });
        setLiveNote(t('live.queued'));
        break;
      case 'task.started':
        setRunPill('running');
        addRow({ icon: '▶️', title: t('step.lifecycle.started'), timeMs: ev.epochMillis, cls: 'lifecycle' });
        setLiveNote(t('live.running'));
        break;
      case 'task.done':
        addRow({ icon: '✅', title: t('step.lifecycle.done'), timeMs: ev.epochMillis, cls: 'good' });
        void finishTask('done');
        break;
      case 'task.failed': {
        const text = ev.text || t('step.lifecycle.failed');
        state.failure = { text, errorCode: ev.errorCode || null, resumable: ev.resumable || false };
        addRow({
          icon: '❌', title: t('step.lifecycle.failed'), detail: shorten(text, 400), cls: 'bad', timeMs: ev.epochMillis,
        });
        const hint = failureHint(text, ev.errorCode);
        if (hint) addRow({ icon: '💡', title: t('step.hint.title'), detail: hint, cls: 'bad' });
        void finishTask('failed');
        break;
      }
      case 'task.cancelled':
        addRow({ icon: '⏹', title: t('step.lifecycle.cancelled'), timeMs: ev.epochMillis, cls: 'lifecycle' });
        void finishTask('cancelled');
        break;
      default:
        break;
    }
  }

  function renderEvent(ev) {
    if (!ev || typeof ev.seq !== 'number') return;
    if (state.seen.has(ev.seq)) return;
    state.seen.add(ev.seq);
    if (ev.seq > state.lastSeq) state.lastSeq = ev.seq;
    state.lastEventAt = Date.now();
    hideEmptyState();

    const type = ev.type || '';
    if (type === 'tool.call') renderToolCall(ev);
    else if (type === 'tool.result') renderToolResult(ev);
    else if (type === 'model.text') renderModelText(ev);
    else if (type === 'model.intent') renderIntent(ev);
    // Not a step: the model's name for the task, shown in the panel heading.
    else if (type === 'task.titled') setTaskTitle(ev.text);
    else if (type === 'steer' || type === 'follow_up' || type === 'steering.undelivered' || type === 'follow_up.undelivered') renderSteer(ev);
    else if (type === 'access.requested') renderAccess(ev);
    else if (type === 'question.asked') renderQuestion(ev);
    else if (type === 'question.answered') resolveQuestionCard(ev, true);
    else if (type === 'question.expired') resolveQuestionCard(ev, false);
    else if (type === 'goal.pinned') renderGoal(ev);
    else if (type === 'plan.update') renderPlan(ev);
    else if (type === 'run.usage') renderUsage(ev);
    else if (type === 'round.start') {
      // A new round is a new plan: what ran before it is history.
      closeCurrentGroup();
      addDivider(t('step.round.divider', { turn: ev.turn != null ? ev.turn : '?', time: fmtClock(ev.epochMillis) }), true);
    }
    else if (type === 'task.created' || type === 'task.started' || type === 'task.done' || type === 'task.failed' || type === 'task.cancelled') renderLifecycle(ev);
    else if (type) renderDecision(ev);

    updateStepCount();
  }

  /**
   * One malformed step must not stop the live view: the stream carries many
   * independently versioned event types, and an unknown shape is still just a row.
   */
  function renderEventSafely(ev) {
    try {
      renderEvent(ev);
    } catch (error) {
      console.error('agent console: could not render step', ev && ev.type, error);
    }
  }

  // ---------------------------------------------------------------------------
  // Following: SSE first, cursor polling as the fallback
  // ---------------------------------------------------------------------------
  function stopFollowing() {
    if (state.sse) {
      state.sse.close();
      state.sse = null;
    }
    state.polling = false;
    state.source = 'idle';
  }

  /** One interval for the whole page: it only re-renders text, never talks to the backend.
   *  100ms 间隔让时间以 0.1 秒跳动，增加运行中的动态感。 */
  function startTicker() {
    if (state.ticker) return;
    state.ticker = setInterval(() => {
      if (!state.running) return;
      if (state.startedAt) $('elapsed').textContent = '⏱ ' + fmtElapsedLive(Date.now() - state.startedAt);
      const idle = Date.now() - (state.lastEventAt || state.startedAt || Date.now());
      $('heartbeat').textContent = idle > 20000
        ? t('live.heartbeat', { seconds: Math.round(idle / 1000) })
        : '';
    }, 100);
  }

  function startFollowing() {
    stopFollowing();
    state.source = 'sse';
    if (typeof EventSource === 'undefined') {
      startPolling(t('live.poll.no_stream'));
      return;
    }
    setSourceBadge('sse');
    const source = new EventSource(apiUrl(streamPath()));
    state.sse = source;
    const onFrame = (event) => {
      if (!event || !event.data) return;
      let payload = null;
      try { payload = JSON.parse(event.data); } catch (ignored) { return; }
      renderEventSafely(payload);
    };
    SSE_EVENT_TYPES.forEach((type) => source.addEventListener(type, onFrame));
    source.onmessage = onFrame;
    source.onerror = () => {
      if (state.sse !== source) return;
      source.close();
      state.sse = null;
      if (!state.finished) startPolling(t('live.poll.disconnected'));
    };
  }

  function startPolling(reason) {
    if (state.sse) { state.sse.close(); state.sse = null; }
    if (state.polling) return;
    state.polling = true;
    state.source = 'poll';
    setSourceBadge('poll');
    setLiveNote(reason || t('live.sync'));

    (async function pollLoop() {
      let failures = 0;
      while (state.polling && !state.finished) {
        try {
          const page = await apiJson(eventsPath(state.lastSeq), {}, 20000);
          failures = 0;
          (page.events || []).forEach(renderEventSafely);
          if (page.resynced) toast(t('live.resynced'), 'warn');
          if (page.done) { await finishTask(page.status || 'done'); return; }
          await sleep(700);
        } catch (error) {
          if (!state.polling || state.finished) return;
          if (error instanceof ApiError && error.status === 404) {
            const recovery = await recoverFinishedTask();
            if (recovery === 'done') return;
            setLiveNote(
              recovery === 'running' ? t('live.log.gone_running') : t('live.log.gone'),
              true,
            );
            stopFollowing();
            setRunningUi(false);
            return;
          }
          failures += 1;
          if (failures >= 5) {
            setLiveNote(t('live.sync.failed', { reason: friendlyError(error) }), true);
          }
          await sleep(Math.min(5000, 700 * failures));
        }
      }
    })();
  }

  /**
   * A cursor poll returned 404: either the task finished and its log went away,
   * or the backend no longer knows the id. Never re-open a stream in a loop —
   * a missing log is a terminal condition for the live view.
   */
  async function recoverFinishedTask() {
    try {
      const status = await apiJson(statusPath(), {}, 8000);
      if (status && status.isDone) {
        await finishTask(statusWord(status));
        return 'done';
      }
      if (status) return 'running';
    } catch (ignored) { /* reported as missing below */ }
    return 'missing';
  }

  // ---------------------------------------------------------------------------
  // Task-scoped LLM override: the model dropdown's value is `provider|model`
  // ---------------------------------------------------------------------------
  // There is no provider picker: each model lives in an `<optgroup>` labelled with its
  // provider, and the option value carries both halves so picking a model also decides
  // the provider. Both selects persist per browser and are wired in `bindEvents`; the two
  // halves live here, at script scope, because `startTask` reads the pick when it submits.
  const MODEL_PICK_SEP = '|';

  /** Split an option value (`provider|model`) into its two halves. */
  function parseModelPick(value) {
    const raw = (value || '').trim();
    const at = raw.indexOf(MODEL_PICK_SEP);
    if (at < 0) return { provider: '', model: raw };
    return { provider: raw.slice(0, at), model: raw.slice(at + 1) };
  }

  // ---------------------------------------------------------------------------
  // The one composer: a new task when idle, a steering message while a task runs
  // ---------------------------------------------------------------------------
  async function submitTask() {
    if (state.submitting) return;
    const text = ($('taskInput').value || '').trim();
    if (!text) {
      setLiveNote(t('submit.empty'), true);
      $('taskInput').focus();
      return;
    }
    if (state.running && state.taskId) {
      await sendSteer(text);
      return;
    }
    await startTask(text);
  }

  async function startTask(text) {
    const task = String(text || '').trim();
    if (!task || state.running || state.submitting) return;
    state.lastTaskText = task;

    resetRunUi();
    // The panel is named at once (by the instruction) and re-named when the model's
    // title arrives, so there is never an unnamed run on screen.
    state.taskText = task;
    showPendingTitle(task);
    // The composer sinks to the bottom as soon as there is a run to watch: the centered
    // hero is the idle page, not a place to read steps.
    setComposerDocked(true);
    state.submitting = true;
    state.running = true;
    state.finished = false;
    state.startedAt = Date.now();
    state.lastEventAt = Date.now();
    setRunningUi(true);
    setRunPill('queued');
    setLiveNote(t('submit.submitting'));
    setSubmitButton('', true, true);
    $('elapsed').textContent = t('submit.elapsed_zero');
    window.scrollTo({ top: 0, behavior: 'smooth' });

    try {
      // The workspace is chosen in the composer (and follows the session that was switched
      // to): it must be a query parameter because the body is the task text.
      const workspaceQuery = state.workspace ? '&workspace=' + enc(state.workspace) : '';
      // Task-scoped LLM overrides.  The model dropdown is provider-grouped, so its value
      // is `provider|model` and the provider half is sent alongside the model name.
      // Blank values keep the backend's defaults — they are never forwarded (same
      // contract as the CLI).
      const modelPick = parseModelPick($('modelSelect').value);
      const effortQuery = ($('effortSelect').value || '').trim();
      const llmQuery =
        (modelPick.provider ? '&providerName=' + enc(modelPick.provider) : '') +
        (modelPick.model    ? '&modelName='    + enc(modelPick.model)    : '') +
        (effortQuery        ? '&reasoningEffort=' + enc(effortQuery)     : '');
      const response = await apiFetch(
        '/api/commands/plain?async=true&sessionId=' + enc(state.session) + workspaceQuery + llmQuery,
        { method: 'POST', headers: { 'Content-Type': 'text/plain;charset=UTF-8' }, body: task },
        180000,
      );
      const raw = await response.text();
      if (!response.ok) {
        let body = raw;
        try { body = JSON.parse(raw); } catch (ignored) { /* keep the text */ }
        throw new ApiError(response.status, body);
      }
      let payload = null;
      try { payload = raw ? JSON.parse(raw) : null; } catch (ignored) { payload = null; }
      const taskId = payload && (payload.id || payload.taskId);
      if (!taskId) {
        throw new Error(t('submit.no_task_id', { detail: shorten(raw || t('submit.empty_response'), 300) }));
      }

      state.taskId = taskId;
      state.viewingTaskId = null; // new run wins over any history view
      // The session now exists with this task's workspace, so the picker goes away.
      setSessionNew(false);
      $('taskInput').value = '';
      autoGrow();
      clearComposerDraft();
      syncUrl();
      setRunPill('queued');
      setLiveNote(t('submit.submitted'));
      startFollowing();
      startTicker();
      // The session and its workspace appear (or change) with this task.
      void loadSessions(false);
    } catch (error) {
      state.running = false;
      setRunningUi(false);
      setRunPill('failed');
      const message = friendlyError(error);
      setLiveNote(t('submit.failed', { reason: message }), true);
      show($('stepsEmpty'), false);
      addRow({ icon: '❌', title: t('submit.failed.title'), detail: message, cls: 'bad' });
      const hint = failureHint(message, error && error.status === 404 ? 'ROUTE' : null);
      if (hint) addRow({ icon: '💡', title: t('step.hint.title'), detail: hint, cls: 'bad' });
      if (!state.backendUp) show($('backendBanner'), true);
      toast(t('submit.failed', { reason: message }), 'err');
    } finally {
      state.submitting = false;
      $('submitBtn').disabled = false;
      syncSubmitButton();
    }
  }


  // ---------------------------------------------------------------------------
  // Finishing a task
  // ---------------------------------------------------------------------------
  function statusWord(status) {
    if (!status) return 'unknown';
    if (status.isDone) {
      if (status.cancelled) return 'cancelled';
      return Number(status.statusCode) === 200 ? 'done' : 'failed';
    }
    return status.processState === 'created' ? 'queued' : 'running';
  }

  async function finishTask(word) {
    if (state.finished) return;
    // A new task can only start after this function re-enables the form; the id
    // guard also covers "查看已有任务" replacing the run while the outcome loads.
    const taskId = state.taskId;
    state.finished = true;
    state.running = false;
    closeCurrentGroup(word);
    stopFollowing();
    setRunningUi(false);
    setRunPill(word === 'unknown' ? 'done' : word);
    // The run's own length, not "now minus the start": a view attached to an old task
    // must not report the time passed since it ran.
    $('elapsed').textContent = state.startedAt ? '⏱ ' + fmtElapsedLive((state.finishedAt || Date.now()) - state.startedAt) : '—';
    $('heartbeat').textContent = '';
    setLiveNote(word === 'failed' ? t('finish.note.failed') :
      word === 'cancelled' ? t('finish.note.cancelled') : t('finish.note.reading'));
    // Keep the form locked until the result is rendered: submitting another task
    // mid-load would race the outcome of the previous one into the new view.
    setSubmitButton('', true, true);

    try {
      let status = null;
      try {
        status = await apiJson(statusPath(), {}, 10000);
      } catch (ignored) { /* the step log is often enough */ }
      if (state.taskId !== taskId) return;

      // The title can land after the last step (a short task, a slow naming request):
      // the envelope has it even when the stream did not.
      if (status && status.title) setTaskTitle(status.title);
      if (status && status.isDone && status.statusCode && Number(status.statusCode) !== 200 && !state.failure) {
        state.failure = { text: status.message || t('step.lifecycle.failed'), errorCode: status.errorCode || null, resumable: !!status.resumable };
      }
      const finalWord = status ? statusWord(status) : word;
      setRunPill(finalWord === 'unknown' ? 'done' : finalWord);

      const result = await fetchResultWithRetry();
      if (state.taskId !== taskId) return;
      renderResult(result, status, taskId);
      const stats = await fetchStats();
      if (state.taskId !== taskId) return;
      renderStats(stats);
      setLiveNote(finalWord === 'failed'
        ? t('finish.note.failed_retry')
        : finalWord === 'cancelled'
          ? t('finish.note.cancelled')
          : t('finish.note.done'));
      if (finalWord === 'done' && !state.replayingFinished) toast(t('finish.toast.done'), 'ok');
      else if (finalWord === 'failed') toast(t('finish.toast.failed'), 'err');
    } finally {
      if (state.taskId === taskId) {
        // The result phase locked the button; the run is over, so give it back.
        $('submitBtn').disabled = false;
        // Put the task text back into the composer so the user can tweak and re-run.
        // If they start fresh, they'll just overwrite it — but having it there is strictly
        // better than a blank box when the failure was "try again with a tweak".
        if (state.lastTaskText) {
          $('taskInput').value = state.lastTaskText;
          autoGrow();
        }
        syncSubmitButton();
      }
      // The task's terminal row is what the sidebar shows; refresh it now instead of
      // waiting for the next poll.
      void loadSessions(false);
    }
  }

  async function fetchResultWithRetry() {
    for (let attempt = 0; attempt < 5; attempt += 1) {
      try {
        const result = await apiJson(resultPath(), {}, 10000);
        if (result) return result;
      } catch (error) {
        if (!(error instanceof ApiError) || (error.status !== 404 && error.status !== 500)) break;
      }
      await sleep(400);
    }
    return null;
  }

  async function fetchStats() {
    try {
      return await apiJson(statsPath(), {}, 8000);
    } catch (ignored) {
      return null;
    }
  }

  // ---------------------------------------------------------------------------
  // Result rendering
  // ---------------------------------------------------------------------------
  function renderStats(stats) {
    state.stats = stats;
    const box = $('resultStats');
    clear(box);
    if (!stats) return;
    const counters = stats.stats || {};
    const chips = [];
    if (stats.elapsedMs != null) chips.push([t('stat.elapsed'), fmtDuration(stats.elapsedMs)]);
    if (counters.rounds) chips.push([t('stat.rounds'), String(counters.rounds)]);
    if (counters.toolCalls) {
      chips.push([t('stat.tool_calls'), String(counters.toolCalls) +
        (counters.toolFailures ? t('stat.tool_failures', { count: counters.toolFailures }) : '')]);
    }
    if (counters.totalTokens) {
      chips.push(['tokens', fmtTokens(counters.totalTokens)]);
      if (counters.cacheReported && counters.inputTokens && counters.cachedInputTokens > 0) {
        chips.push([t('stat.cache_hit'), Math.round(100 * counters.cachedInputTokens / counters.inputTokens) + '%']);
      }
    } else if (counters.modelRequests) {
      chips.push([t('stat.model_requests'), t('stat.request_count', { count: counters.modelRequests })]);
    }
    chips.forEach(([label, value]) => {
      const chip = el('span', 'stat-chip');
      chip.appendChild(el('b', '', value));
      chip.appendChild(document.createTextNode(label));
      box.appendChild(chip);
    });
  }

  /** One titled block of the result. `cls` adds its icon class, `wide` spans the evidence grid.
   *  Passing `collapsed: true` tucks the body under its h3 by default; the h3 becomes a clickable toggle. */
  function section(title, content, options) {
    const extra = options ? options.cls : '';
    const collapsed = !!(options && options.collapsed);
    const wrap = el('div', 'result-section' + (extra ? ' ' + extra : '') + (collapsed ? ' collapsed' : '') + (options && options.wide ? ' wide' : ''));
    const h3 = el('h3', '', title);
    h3.addEventListener('click', () => wrap.classList.toggle('collapsed'));
    wrap.appendChild(h3);
    wrap.appendChild(content);
    return wrap;
  }

  /** True when two texts say the same thing up to whitespace, or one contains the other. */
  function sameAnswer(a, b) {
    const x = a.replace(/\s+/g, ' ').trim();
    const y = b.replace(/\s+/g, ' ').trim();
    return x.includes(y) || y.includes(x) ||
      (y.length > 60 && x.includes(y.slice(0, 60))) || (x.length > 60 && y.includes(x.slice(0, 60)));
  }

  /**
   * Title + instruction of the task a rendered result belongs to.
   *
   * Switching tasks inside a session (`jumpToTask`) renders another task's result while the
   * live run keeps its own naming in `state.taskTitle` / `state.taskText`. The heading must
   * follow the result on screen, so a task that is not the live one is read from the session
   * tree — the same rows the sidebar and the dot rail label themselves with.
   */
  function titleStateFor(taskId) {
    const owner = taskId || state.resultTaskId || state.viewingTaskId || state.taskId;
    if (owner && owner !== state.taskId) {
      const known = findKnownTask(owner);
      return { title: (known && known.title) || '', text: (known && known.instruction) || '' };
    }
    return { title: state.taskTitle, text: state.taskText };
  }

  /**
   * The outcome hero: state icon, status pill, the task's title and, under it, the
   * instruction the title stands for. Rendered on its own so a title that arrives after
   * the result (a short task, a slow naming request) refreshes it in place.
   */
  function renderResultHeading(word, taskId) {
    const kind = { done: 'ok', failed: 'err', cancelled: 'warn' }[word] || 'warn';
    const card = $('resultCard');
    card.classList.toggle('is-failed', word === 'failed');
    card.classList.toggle('is-cancelled', word === 'cancelled');
    const pill = $('resultBadge');
    pill.className = 'pill ' + kind;
    pill.textContent = statusText(word);
    const icon = $('resultIcon');
    icon.className = 'result-icon ' + kind;
    icon.textContent = { done: '✓', failed: '✕', cancelled: '⏹' }[word] || '·';
    icon.title = statusText(word);
    // The model's title names the task; without one the instruction does, more quietly.
    const view = titleStateFor(taskId);
    const heading = $('resultTitle');
    heading.textContent = view.title || shorten(view.text, 80) || t('result.title');
    heading.classList.toggle('fallback', !view.title);
    heading.title = view.text || '';
    // The instruction stays visible under the title, so the outcome is never read out of
    // context once a short model-written title replaces it in the heading.
    const taskLine = $('resultTaskLine');
    const instruction = (view.text || '').trim();
    taskLine.textContent = view.title && instruction ? shorten(instruction, 140) : '';
    taskLine.title = view.title ? instruction : '';
    taskLine.hidden = !taskLine.textContent;
  }

  /** Why the task failed, in the reader's terms: the reason first, then what to do about it. */
  function renderFailure(text, status) {
    const code = (state.failure && state.failure.errorCode) || (status && status.errorCode);
    const alert = el('div', 'alert');
    const title = el('div', 'alert-title');
    title.appendChild(el('b', '', t('step.lifecycle.failed')));
    if (code) title.appendChild(el('span', 'alert-code', code));
    alert.appendChild(title);
    alert.appendChild(el('div', 'alert-reason', text));
    const hint = failureHint(text, code);
    if (hint) alert.appendChild(el('div', 'alert-hint', t('step.hint.inline') + hint));
    if (state.lastTaskText) {
      const actions = el('div', 'alert-actions');
      const retry = el('button', 'btn small', t('result.retry'));
      retry.type = 'button';
      retry.addEventListener('click', () => {
        toast(t('result.retry.toast'), 'ok');
        startTask(state.lastTaskText);
      });
      actions.appendChild(retry);
      alert.appendChild(actions);
    }
    return alert;
  }

  /**
   * Render one task's result.
   *
   * [taskId] is the task whose workspace the paths in the result point into ("写出的文件",
   * "工作区"): clicking one asks the backend to list/preview it. The live-run path passes
   * `state.taskId`, the history path the task it jumped to; the fallback covers both.
   */
  function renderResult(result, status, taskId) {
    const ownerTaskId = taskId || state.viewingTaskId || state.taskId;
    const card = $('resultCard');
    const body = $('resultBody');
    clear(body);
    show(card, true);

    const word = status ? statusWord(status) : (state.failure ? 'failed' : 'done');
    state.resultTaskId = ownerTaskId || null;
    state.resultWord = word;
    renderResultHeading(word, state.resultTaskId);

    const failureText = (state.failure && state.failure.text) ||
      (status && status.message) || t('result.failure.fallback');
    if (word === 'failed') body.appendChild(renderFailure(failureText, status));

    if (!result) {
      body.appendChild(section(t('section.conclusion'), el('p', 'answer-empty',
        t('result.no_result_hint')),
        { cls: 'answer-section' }));
      $('rawJson').textContent = status ? JSON.stringify(status, null, 2) : '';
      // Without a structured result the step log is the evidence: leave it open.
      finishResultLayout(false);
      return;
    }

    // The answer is the result: one primary text, not two competing ones. The model's own
    // closing words (`result.finalModelText`) win — verbatim full-length Markdown written
    // before the run ended — and the engine's `summary` is the fallback when the model
    // never produced a text-only answer (a tool-loop-only run, a task that failed mid-round,
    // etc.). A differing summary still follows in a fold so the reader can compare.
    //
    // Same source for both the live-run finish path (finishTask → fetchResultWithRetry)
    // and the history-view path (jumpToTask → fetch /result directly) — the backend now
    // carries finalModelText on every CommandResult, so the two paths finally agree.
    const answer = String(result.finalModelText || '').trim();
    const summary = String(result.summary || '').trim();
    const primaryText = answer || summary;
    if (primaryText) {
      const md = el('div', 'markdown answer-body');
      md.appendChild(renderMarkdown(primaryText));
      body.appendChild(section(word === 'failed' ? t('result.partial_output') : t('section.conclusion'), md, { cls: 'answer-section' }));
    } else if (word !== 'failed') {
      body.appendChild(section(t('section.conclusion'), el('p', 'answer-empty', t('result.no_text_answer')),
        { cls: 'answer-section' }));
    }
    if (answer && summary && !sameAnswer(answer, summary)) {
      const fold = el('details', 'more');
      fold.appendChild(el('summary', '', t('result.engine_summary', { chars: fmtChars(summary) })));
      const md = el('div', 'markdown');
      md.appendChild(renderMarkdown(summary));
      fold.appendChild(md);
      body.appendChild(section(t('section.summary'), fold, { cls: 'sec-summary' }));
    }

    // Next actions sit right under the answer: they are what the reader does with it.
    if (Array.isArray(result.nextSuggestions) && result.nextSuggestions.length) {
      const next = el('div', 'next-grid');
      result.nextSuggestions.slice(0, 5).forEach((suggestion) => {
        const text = String(suggestion || '').trim();
        if (!text) return;
        const button = el('button', 'next');
        button.type = 'button';
        button.title = t('result.next.title', { text });
        button.appendChild(el('span', 'next-text', text));
        button.appendChild(el('span', 'next-go', t('result.next.go')));
        button.addEventListener('click', () => {
          toast(t('result.next.started', { text: shorten(text, 60) }), 'ok');
          startTask(text);
        });
        next.appendChild(button);
      });
      if (next.children.length) body.appendChild(section(t('result.next.section'), next, { cls: 'sec-next' }));
    }

    // --- Evidence: two-up cards; wide tables and logs span both columns ---
    const grid = el('div', 'result-grid');
    if (Array.isArray(result.keyFindings) && result.keyFindings.length) {
      const list = el('ul');
      result.keyFindings.forEach((item) => list.appendChild(el('li', '', item)));
      grid.appendChild(section(t('section.findings'), list, { cls: 'sec-findings', wide: true }));
    }
    if (result.fields && Object.keys(result.fields).length) {
      const table = el('table');
      Object.entries(result.fields).forEach(([key, value]) => {
        const row = el('tr');
        row.appendChild(el('th', '', key));
        row.appendChild(el('td', '', value));
        table.appendChild(row);
      });
      grid.appendChild(section(t('section.fields'), table, { cls: 'sec-fields' }));
    }
    if (Array.isArray(result.filesChanged) && result.filesChanged.length) {
      const list = el('ul');
      result.filesChanged.forEach((file) => {
        const item = el('li', 'files');
        // Each entry is a clickable path: the backend reads it inside this task's workspace
        // (`filesChanged` is usually relative, which the backend resolves for us).
        const link = el('button', 'file-link', file);
        link.type = 'button';
        link.title = t('result.file.open', { path: file });
        link.addEventListener('click', () => { void openTaskFile(ownerTaskId, file); });
        item.appendChild(link);
        list.appendChild(item);
      });
      grid.appendChild(section(t('section.files'), list, { cls: 'sec-files', collapsed: true }));
    }
    if (Array.isArray(result.problems) && result.problems.length) {
      const list = el('ul');
      result.problems.forEach((problem) => list.appendChild(el('li', '', problem)));
      grid.appendChild(section(t('section.problems'), list, { cls: 'sec-problems', wide: true }));
    }
    if (Array.isArray(result.links) && result.links.length) {
      const list = el('ul');
      result.links.slice(0, 100).forEach((link) => {
        const item = el('li');
        if (/^https?:\/\//i.test(String(link))) {
          const anchor = el('a', '', link);
          anchor.href = link;
          anchor.target = '_blank';
          anchor.rel = 'noopener noreferrer';
          item.appendChild(anchor);
        } else {
          item.textContent = link;
        }
        list.appendChild(item);
      });
      grid.appendChild(section(t('section.links'), list, { cls: 'sec-links' }));
    }
    if (result.workspace) {
      const path = el('div', 'path');
      // The workspace is a directory on the backend: clicking it opens the folder listing.
      const dirPath = el('code', 'path-link', result.workspace);
      dirPath.title = t('result.workspace.open', { path: result.workspace });
      dirPath.setAttribute('role', 'button');
      dirPath.tabIndex = 0;
      const browse = () => { void openTaskDir(ownerTaskId, result.workspace); };
      dirPath.addEventListener('click', browse);
      dirPath.addEventListener('keydown', (event) => {
        if (event.key === 'Enter' || event.key === ' ') { event.preventDefault(); browse(); }
      });
      path.appendChild(dirPath);
      const copy = el('button', 'btn small ghost', t('result.copy_path'));
      copy.type = 'button';
      copy.addEventListener('click', async () => {
        toast((await copyText(result.workspace)) ? t('result.path_copied') : t('copy.failed'), 'ok');
      });
      path.appendChild(copy);
      grid.appendChild(section(t('section.workspace'), path, { cls: 'sec-workspace', collapsed: true }));
    }

    // --- Fields the backend already computed ---

    if (result.xsqlResultSet && Array.isArray(result.xsqlResultSet) && result.xsqlResultSet.length) {
      const table = el('table', 'md-table');
      const cols = Object.keys(result.xsqlResultSet[0]);
      const thead = el('thead');
      const headRow = el('tr');
      cols.forEach((c) => { headRow.appendChild(el('th', '', c)); });
      thead.appendChild(headRow); table.appendChild(thead);
      const tbody = el('tbody');
      result.xsqlResultSet.slice(0, 500).forEach((row) => {
        const tr = el('tr');
        cols.forEach((c) => {
          const td = el('td');
          const v = row[c];
          td.textContent = v === null || v === undefined ? '' : String(v);
          tr.appendChild(td);
        });
        tbody.appendChild(tr);
      });
      table.appendChild(tbody);
      grid.appendChild(section(t('section.sql_rows', { count: Math.min(result.xsqlResultSet.length, 500) }), table, { cls: 'sec-sql', wide: true }));
    }

    // pageSummary — the page-level compress. Only show if the answer did not already cover it.
    if (result.pageSummary && String(result.pageSummary).trim() &&
        !(answer && sameAnswer(answer, String(result.pageSummary)))) {
      const mdWrap = el('div', 'markdown');
      mdWrap.appendChild(renderMarkdown(result.pageSummary));
      grid.appendChild(section(t('section.page_summary'), mdWrap, { cls: 'sec-page', wide: true }));
    }

    // timings — how the run spent its time, if the backend broke it down.
    if (result.timings && typeof result.timings === 'object' && Object.keys(result.timings).length) {
      const frag = document.createDocumentFragment();
      const chips = el('div', 'result-stats');
      Object.entries(result.timings).forEach(([k, v]) => {
        if (v == null) return;
        let label = k;
        let value = v;
        if (typeof v === 'number' && k.toLowerCase().includes('ms')) {
          chips.appendChild(buildStatChip(fmtMs(v), k));
          return;
        }
        if (typeof v === 'number') {
          chips.appendChild(buildStatChip(String(v), k));
          return;
        }
        // non-numeric: render as a small pre block
        frag.appendChild(el('div', '', k + ': ' + String(v)));
      });
      const box = document.createDocumentFragment();
      box.appendChild(chips);
      grid.appendChild(section(t('section.timings'), box, { cls: 'sec-timings', collapsed: true }));
    }

    // failureDetail — structured failure evidence from the finish gate / repair loop.
    if (failureText && result.failureDetail && typeof result.failureDetail === 'object' &&
        Object.keys(result.failureDetail).length && word === 'failed') {
      const details = el('details', 'more');
      const label = el('summary', '', t('section.failure_evidence_detail'));
      details.appendChild(label);
      const pre = el('pre');
      pre.textContent = JSON.stringify(result.failureDetail, null, 2);
      details.appendChild(pre);
      grid.appendChild(section(t('section.evidence'), details, { cls: 'sec-evidence', wide: true }));
    }

    if (grid.children.length) body.appendChild(grid);
    $('rawJson').textContent = JSON.stringify(result, null, 2);
    renderTaskNav();
    finishResultLayout();
  }

  /**
   * A finished run belongs to its result: collapse the execution log to a slim
   * strip and bring the strip + the result underneath into view once.
   */
  function finishResultLayout(collapse) {
    if (collapse !== false) setRunCollapsed(true);
    if (state.resultRevealed) return;
    state.resultRevealed = true;
    const anchor = $('runPanel') || $('resultCard');
    setTimeout(() => anchor && anchor.scrollIntoView({ behavior: 'smooth', block: 'start' }), 120);
  }

  function failureHint(text, code) {
    const value = String(text || '').toLowerCase();
    if (code === 'ROUTE') return t('hint.route');
    // Matches the backend's own wording in both languages; it is not UI copy.
    if (/连不上后端|请求超时|cannot reach|timed out/i.test(text || '')) {
      return t('hint.no_backend');
    }
    if (code === 'TOKEN_BUDGET') {
      return t('hint.token_budget');
    }
    if (code === 'NOOP_LIMIT') {
      return t('hint.noop_limit');
    }
    if (code === 'CANCELLED') return t('hint.cancelled');
    if (value.includes('llm') || value.includes('api key') || value.includes('no model') || value.includes('model is not configured')) {
      return t('hint.missing_key');
    }
    if (value.includes('approval') || value.includes('access') || value.includes('permission')) {
      return t('hint.needs_approval');
    }
    if (value.includes('browser') || value.includes('chrome') || value.includes('cdp')) {
      return t('hint.browser');
    }
    return null;
  }

  // ---------------------------------------------------------------------------
  // Steering and cancelling
  // ---------------------------------------------------------------------------
  /** Send the composer text to the running task instead of starting a new one. */
  async function sendSteer(text) {
    if (!state.running || !state.taskId) {
      toast(t('steer.no_task'), 'warn');
      return false;
    }
    if (state.steering) return false;
    state.steering = true;
    const deliverAs = $('followupToggle').checked ? 'followUp' : 'steer';
    setSubmitButton('', true, true);
    try {
      const payload = await apiJson(inputPath(), {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ text, deliverAs }),
      }, 15000);
      if (payload && payload.accepted) {
        $('taskInput').value = '';
        autoGrow();
        toast((payload.message || t('steer.queued')) + t('steer.accepted_suffix'), 'ok');
        return true;
      }
      // The text stays in the composer: the task ended while the user was typing.
      toast((payload && payload.message) || t('steer.not_delivered'), 'warn');
      return false;
    } catch (error) {
      toast(t('steer.failed', { reason: friendlyError(error) }), 'err');
      return false;
    } finally {
      state.steering = false;
      // The box was emptied on success, so this also turns the button back into the stop
      // control the run started with.
      syncSubmitButton();
    }
  }

  async function cancelTask() {
    if (!state.running || !state.taskId) {
      toast(t('cancel.no_task'), 'warn');
      return;
    }
    const ok = await confirmWithTimeout(t('cancel.confirm.title'),
      t('cancel.confirm.body'),
      { timeoutMs: 2500, danger: true });
    if (!ok) return;
    try {
      const payload = await apiJson(cancelPath(), { method: 'POST' }, 15000);
      if (payload && payload.cancelled) {
        toast(t('cancel.requested'), 'warn');
        setLiveNote(t('cancel.stopping'));
      } else if (payload && payload.message) {
        toast(payload.message, 'warn');
      }
    } catch (error) {
      toast(t('cancel.failed', { reason: friendlyError(error) }), 'err');
    }
  }

  /**
   * Promise-based confirm — replaces window.confirm with a styled dialog and an optional
   * auto-cancel timer so a stray click does not accidentally blow away a long-running task.
   *
   * @param {string} title      Dialog heading.
   * @param {string} body       Help text explaining what the action will / will not do.
   * @param {object} opts
   * @param {number} [opts.timeoutMs=0]  0 = no auto-cancel; otherwise auto-cancels with remaining seconds shown.
   * @param {boolean} [opts.danger=false]  True → "确认" button turns red.
   * @returns {Promise<boolean>}         Resolves when the user clicks, or when the timer expires (false).
   */
  function confirmWithTimeout(title, body, opts) {
    const options = opts || {};
    const timeoutMs = options.timeoutMs || 0;
    return new Promise((resolve) => {
      const d = $('confirmDialog');
      $('confirmTitle').textContent = title || t('confirm.ok');
      $('confirmBody').textContent = body || '';
      const okBtn = $('confirmOk');
      okBtn.textContent = options.okText || t('confirm.ok');
      okBtn.classList.toggle('danger', !!options.danger);
      const cancelBtn = $('confirmCancel');
      cancelBtn.textContent = options.cancelText || t('confirm.cancel');
      const countdown = $('confirmCountdown');
      let remaining = Math.ceil(timeoutMs / 1000);
      let intervalId = null;
      if (timeoutMs > 0) {
        countdown.textContent = t('confirm.auto_cancel', { count: remaining });
        intervalId = setInterval(() => {
          remaining -= 1;
          if (remaining <= 0) {
            clearInterval(intervalId); intervalId = null;
            countdown.textContent = t('confirm.auto_cancel.final');
          } else {
            countdown.textContent = t('confirm.auto_cancel', { count: remaining });
          }
        }, 1000);
        setTimeout(() => {
          if (intervalId) { clearInterval(intervalId); intervalId = null; }
          if (d.open) { d.close(); resolve(false); }
        }, timeoutMs);
      } else {
        countdown.textContent = '';
      }
      const cleanup = (result) => {
        if (intervalId) { clearInterval(intervalId); intervalId = null; }
        d.close();
        okBtn.removeEventListener('click', onOk);
        cancelBtn.removeEventListener('click', onCancel);
        d.removeEventListener('close', onClose);
        resolve(!!result);
      };
      const onOk = () => cleanup(true);
      const onCancel = () => cleanup(false);
      const onClose = () => cleanup(false);
      okBtn.addEventListener('click', onOk);
      cancelBtn.addEventListener('click', onCancel);
      d.addEventListener('close', onClose, { once: true });
      if (typeof d.showModal === 'function') d.showModal();
      else d.setAttribute('open', '');
    });
  }

  // ---------------------------------------------------------------------------
  // UI state
  // ---------------------------------------------------------------------------
  /**
   * Mid-run the composer sends one of two things, and the only difference is *when* the
   * text reaches the agent: a steer lands at the next model round-trip and redirects the
   * step that is already running, while a follow-up waits for that step to finish and then
   * becomes the next instruction. A bare checkbox cannot say that, so the label spells out
   * the armed behaviour and the change announces it once, in full.
   */
  function syncFollowupMode(announce) {
    const toggle = $('followupToggle');
    if (!toggle) return;
    const followUp = toggle.checked;
    $('followupLabel').textContent = followUp
      ? t('followup.mode.queue')
      : t('followup.label');
    if (announce) {
      toast(followUp
        ? t('followup.switched.queue')
        : t('followup.switched.steer'), 'ok');
    }
  }

  function setRunningUi(running) {
    show($('cancelBtn'), running);
    show($('runningOptions'), running);
    show($('examples'), !running);
    $('submitBtn').disabled = false;
    $('taskInput').placeholder = composerPlaceholder(running);
    $('runPill').classList.toggle('pulse', running);
    document.querySelectorAll('#examples .ex').forEach((button) => { button.disabled = running; });
    syncSubmitButton();
    autoGrow();
  }

  /**
   * The composer's single button, in its three states: ↑ starts a task (or sends a steer
   * while one runs), ■ stops the running task, and a spinner replaces both while a
   * request is in flight.
   */
  function syncSubmitButton() {
    const btn = $('submitBtn');
    if (!btn) return;
    // A request in flight owns the button; the input's events must not overwrite the spinner.
    if (state.submitting || state.steering) return;
    const running = !!state.running;
    const hasText = !!($('taskInput').value || '').trim();
    const stop = running && !hasText;
    btn.classList.toggle('stop', stop);
    btn.textContent = stop ? '■' : '↑';
    btn.title = stop
      ? t('run.stop')
      : (running ? t('composer.steer.title') : t('composer.submit.title'));
    btn.setAttribute('aria-label', stop ? t('run.stop') : (running ? t('composer.steer.aria') : t('composer.submit.aria')));
  }

  /** Control the submit button text + optional spinner for loading states. */
  function setSubmitButton(label, loading, disabled) {
    const btn = $('submitBtn');
    btn.innerHTML = loading
      ? '<span class="spinner" aria-hidden="true"></span>' + label
      : label;
    if (disabled !== undefined) btn.disabled = disabled;
  }

  function resetRunUi() {
    stopFollowing();
    state.taskId = null;
    state.viewingTaskId = null;
    state.running = false;
    state.finished = false;
    state.lastSeq = 0;
    state.seen.clear();
    state.toolRows.clear();
    state.questionCards.clear();
    state.startedAt = null;
    state.lastEventAt = null;
    state.stats = null;
    state.failure = null;
    state.source = 'idle';
    state.resultRevealed = false;
    state.resultTaskId = null;
    state.finalModelText = null;
    state.finishedAt = null;
    state.replayingFinished = false;
    state.currentGroup = null;
    setRunCollapsed(false);
    clear($('steps'));
    const empty = el('div', 'empty');
    empty.id = 'stepsEmpty';
    empty.appendChild(el('div', 'empty-icon', '🤖'));
    const headline = el('p');
    headline.appendChild(el('b', '', t('run.empty.title')));
    empty.appendChild(headline);
    empty.appendChild(el('p', 'muted', t('run.empty.subtitle')));
    $('steps').appendChild(empty);

    show($('resultCard'), false);
    show($('jumpBtn'), false);
    show($('cancelBtn'), false);
    setSourceBadge('none');
    $('elapsed').textContent = '';
    $('heartbeat').textContent = '';
    $('stepCount').textContent = '';
    setLiveNote(t('run.live_note.no_task'));
    $('resultBody').innerHTML = '';
    $('resultStats').innerHTML = '';
    $('rawJson').textContent = '';
    resetTaskTitle();
    updateRunIntentLine('');
    $('taskInput').placeholder = t('task.placeholder');
    setRunPill('idle');
    setRunningUi(false);
  }

  // ---------------------------------------------------------------------------
  // Existing task loading (?task= or the advanced field)
  // ---------------------------------------------------------------------------
  async function loadExistingTask(taskId) {
    if (!taskId) return;
    if (state.running) {
      toast(t('load.busy'), 'warn');
      return;
    }
    resetRunUi();
    setComposerDocked(true);
    state.taskId = taskId;
    state.running = true;
    state.finished = false;
    state.startedAt = Date.now();
    state.lastEventAt = Date.now();
    setRunningUi(true);
    setLiveNote(t('load.reading', { id: taskId.slice(0, 8) }));
    // The session tree already knows what this task was asked to do: name the panel with
    // it until the model's title arrives (from the status envelope or the replayed log).
    const known = findKnownTask(taskId);
    state.taskText = (known && known.instruction) || '';
    if (known && known.title) setTaskTitle(known.title);
    else showPendingTitle(state.taskText || t('load.task_label', { id: taskId.slice(0, 8) }));
    syncUrl();
    try {
      const status = await apiJson(statusPath(), {}, 10000);
      if (status && status.startedTime) state.startedAt = Date.parse(status.startedTime) || Date.now();
      if (status && status.title) setTaskTitle(status.title);
      // A task restored while it is blocked on `system.askUser`: the replayed steps normally
      // carry the card, but a compacted log would hide it, so the status field seeds it.
      const pending = status && status.pendingQuestion;
      if (pending && pending.questionId) {
        renderQuestion({
          type: 'question.asked',
          detail: pending,
          epochMillis: Date.parse(pending.askedAt) || Date.now(),
        });
      }
      // An already-finished task is a replay, not a run that ends while we watch it: the
      // outcome is reported quietly (no "任务完成" toast) when the replayed log completes.
      if (status && status.isDone) state.replayingFinished = true;
      // Replay the retained step log even for a finished task: the steps are what
      // makes the result readable, and an empty log simply means the backend no
      // longer has them (the terminal event then arrives from the polling fallback).
      setLiveNote(status && status.isDone
        ? t('load.replay_done')
        : t('load.replay_running', { id: taskId.slice(0, 8) }));
      startFollowing();
      startTicker();
    } catch (error) {
      if (error instanceof ApiError && error.status === 404) {
        state.running = false;
        setRunningUi(false);
        setRunPill('notfound');
        setLiveNote(t('load.not_found'), true);
      } else {
        state.running = false;
        setRunningUi(false);
        setRunPill('failed');
        setLiveNote(t('load.failed', { reason: friendlyError(error) }), true);
      }
    }
  }

  // ---------------------------------------------------------------------------
  // Sidebar: workspaces -> sessions
  // ---------------------------------------------------------------------------
  /**
   * The sidebar's own preferences: whether the panel is collapsed and which workspace
   * groups are folded. Persisted because a folded workspace is a deliberate choice, not a
   * per-visit accident.
   */
  function readSidebarPrefs() {
    try {
      const parsed = JSON.parse(readStore(STORE_SIDEBAR) || '{}');
      return parsed && typeof parsed === 'object' ? parsed : {};
    } catch (ignored) {
      return {};
    }
  }

  function writeSidebarPrefs() {
    writeStore(STORE_SIDEBAR, JSON.stringify({
      collapsed: !!state.sidebarCollapsed,
      groups: state.sidebarGroups || {},
      expanded: state.sidebarExpanded || {},
    }));
  }

  function applySidebarLayout() {
    // One class on <body> drives the layout: it zeroes --sidebar-w (the content's left
    // padding and the composer's left edge follow it) and hides the column.
    document.body.classList.toggle('sidebar-collapsed', !!state.sidebarCollapsed);
    // The opener only renders while the column is hidden (see .sidebar-opener), so it is a
    // one-way "show the column" control; collapsing lives in the column's own head.
    const toggle = $('sidebarToggle');
    if (toggle) toggle.setAttribute('aria-expanded', String(!state.sidebarCollapsed));
  }

  function setSidebarCollapsed(collapsed) {
    state.sidebarCollapsed = !!collapsed;
    writeSidebarPrefs();
    applySidebarLayout();
  }

  function initSidebar() {
    const prefs = readSidebarPrefs();
    // Default collapsed on first visit — the main area is always for the result, so the
    // sidebar only opens when the operator actually wants to resume a session. Opening
    // it once writes the preference, and we always respect what the user last chose.
    state.sidebarCollapsed = prefs.collapsed === undefined ? true : !!prefs.collapsed;
    state.sidebarGroups = prefs.groups && typeof prefs.groups === 'object' ? prefs.groups : {};
    state.sidebarExpanded = prefs.expanded && typeof prefs.expanded === 'object' ? prefs.expanded : {};
    applySidebarLayout();
  }

  // ---------------------------------------------------------------------------
  // Task workspace: chosen in the settings dialog, sent with every submission
  // ---------------------------------------------------------------------------
  /**
   * Fill the dialog's workspace select from the session tree.
   *
   * The tree's durable groups are exactly the directories a task may run in; a stored choice
   * that is no longer listed (its sessions expired) stays selectable, so the operator sees
   * what will be sent instead of it silently becoming "temporary".
   */
  function renderWorkspaceOptions() {
    const select = $('workspaceSelect');
    if (!select) return;
    const current = state.workspace || '';
    const paths = [];
    ((state.sessionTree && state.sessionTree.workspaces) || []).forEach((group) => {
      if (!group.temporary && group.path) paths.push(group.path);
    });
    clear(select);
    const fallback = el('option', '', t('workspace.temporary'));
    fallback.value = '';
    select.appendChild(fallback);
    paths.forEach((path) => {
      const option = el('option', '', path);
      option.value = path;
      select.appendChild(option);
    });
    if (paths.length === 0 && !current) {
      const hint = document.createElement('option');
      hint.value = '';
      hint.disabled = true;
      hint.textContent = t('workspace.none');
      hint.style.color = 'var(--muted2)';
      select.appendChild(hint);
    }
    if (current && !paths.includes(current)) {
      const stale = el('option', '', t('workspace.stale', { path: current }));
      stale.value = current;
      select.appendChild(stale);
    }
    const browse = el('option', '', t('workspace.browse'));
    browse.value = '__browse__';
    select.appendChild(browse);
    select.value = current;
  }

  /**
   * 拉取 /api/system/browsers 并渲染浏览器列表 dialog。
   * 每次打开 dialog 时调用（不是周期性刷新）。
   *
   * 分两块展示：
   * - Extension 已连接 / 等待中的浏览器（WebSocket relay 接入）
   * - 已注册的二进制解析器通道（BrowserBinaryResolverRegistry）
   */
  let _browsersCache = null;
  async function renderBrowsersDialog() {
    const list = $('browsersList');
    const count = $('browsersCount');
    if (!list) return;

    // Loading placeholder
    list.innerHTML = '<div class="browsers-loading">' + t('browsers.loading') + '</div>';

    let data;
    try {
      const resp = await apiFetch('/api/system/browsers');
      if (!resp.ok) throw new Error('HTTP ' + resp.status);
      data = await resp.json();
      _browsersCache = data;
    } catch (err) {
      // Fallback to cached data if a previous fetch succeeded
      if (_browsersCache) data = _browsersCache;
      else {
        list.innerHTML = '<div class="browsers-error">'
          + t('browsers.load_failed', { reason: err && err.message ? err.message : String(err) }) + '</div>';
        if (count) count.textContent = '—';
        return;
      }
    }

    const binaryItems = (data && data.items) || [];
    const ext = (data && data.extension) || {};
    const extItems = ext.items || [];
    if (count) count.textContent = binaryItems.length;

    // Browser icon mapping — a simple emoji per family
    const iconFor = (id) => {
      const lower = String(id).toLowerCase();
      if (lower.includes('chrome')) return '🟦';
      if (lower.includes('edge')) return '🟩';
      if (lower.includes('brave')) return '🦁';
      if (lower.includes('ego')) return '🕵️';
      if (lower.includes('firefox')) return '🦊';
      if (lower.includes('safari')) return '🧭';
      return '🌐';
    };
    const iconForFamily = (family) => {
      if (!family) return '🌐';
      return iconFor(family);
    };

    list.innerHTML = '';

    // ---------- Section 1: Extension 已连接浏览器 ----------
    if (extItems.length > 0) {
      list.appendChild(el('div', 'browser-section-title',
        (ext.connectedCount || ext.pendingCount)
          ? t('browsers.ext.title_detail', {
            total: extItems.length, connected: ext.connectedCount || 0, pending: ext.pendingCount || 0,
          })
          : t('browsers.ext.title', { count: extItems.length })));

      extItems.forEach((e) => {
        const card = el('div', 'browser-card' + (e.connected ? '' : ' pending'), '');
        const header = el('div', 'browser-card-header', '');
        header.appendChild(el('div', 'browser-icon', iconForFamily(e.family)));
        const displayName = e.name || (e.family ? (e.family.charAt(0).toUpperCase() + e.family.slice(1)) : t('browsers.browser'));
        header.appendChild(el('div', 'browser-name', displayName));
        const badges = el('div', 'browser-badges', '');
        badges.appendChild(el('span', 'browser-ext-badge', 'Extension'));
        if (e.connected) {
          badges.appendChild(el('span', 'badge ok', t('browsers.connected')));
        } else {
          badges.appendChild(el('span', 'badge busy', t('browsers.pending')));
        }
        header.appendChild(badges);
        card.appendChild(header);

        const meta = el('div', 'browser-card-meta', '');
        if (e.version || e.family) {
          const verRow = el('div', 'browser-path', '');
          verRow.appendChild(el('span', 'browser-path-label', t('browsers.version')));
          verRow.appendChild(el('span', 'browser-path exists',
            (e.name || e.family || t('browsers.browser')) + (e.version ? ' ' + e.version : '')));
          meta.appendChild(verRow);
        }
        const sessionRow = el('div', 'browser-path', '');
        sessionRow.appendChild(el('span', 'browser-path-label', t('browsers.session')));
        sessionRow.appendChild(el('span', 'browser-path unknown',
          e.sessionId.slice(0, 8) + '…'));
        meta.appendChild(sessionRow);
        if (e.attachChannel) {
          const hintRow = el('div', 'browser-path', '');
          hintRow.appendChild(el('span', 'browser-path-label', t('browsers.channel')));
          hintRow.appendChild(el('span', 'browser-path unknown', e.attachChannel));
          meta.appendChild(hintRow);
        }
        if (!e.connected) {
          const tipRow = el('div', 'browser-ext-wait', t('browsers.ext.wait'));
          meta.appendChild(tipRow);
        }
        card.appendChild(meta);
        list.appendChild(card);
      });
    } else {
      list.appendChild(el('div', 'browser-section-title', t('browsers.ext.section')));
      const hint = el('div', 'browser-ext-wait', t('browsers.ext.hint'));
      hint.style.border = '1px dashed var(--border-soft)';
      hint.style.borderRadius = '9px';
      hint.style.padding = '10px 12px';
      hint.style.background = 'var(--surface-input)';
      list.appendChild(hint);
    }

    // ---------- Section 2: 已注册二进制通道 ----------
    if (binaryItems.length > 0) {
      list.appendChild(el('div', 'browser-section-title', t('browsers.registered', { count: binaryItems.length })));
      binaryItems.forEach((b) => {
        const card = el('div', 'browser-card', '');
        // header row: icon + name + badges
        const header = el('div', 'browser-card-header', '');
        header.appendChild(el('div', 'browser-icon', iconFor(b.id)));
        header.appendChild(el('div', 'browser-name', b.id));
        const badges = el('div', 'browser-badges', '');
        // Stealth badge
        const stealth = el('span', 'badge ' + (b.stealthInjectable ? 'busy' : 'info'),
          b.stealthInjectable ? 'Stealth' : t('browsers.fingerprint'));
        badges.appendChild(stealth);
        // Source badge
        const src = el('span', 'badge', b.source === 'config' ? t('browsers.source.config') : t('browsers.source.builtin'));
        badges.appendChild(src);
        // Binary exists badge
        if (b.binaryExists === true) badges.appendChild(el('span', 'badge ok', t('browsers.installed')));
        else if (b.binaryExists === false) badges.appendChild(el('span', 'badge err', t('browsers.not_found')));
        header.appendChild(badges);
        card.appendChild(header);

        // meta row: aliases + binary path
        const meta = el('div', 'browser-card-meta', '');
        const aliasesRow = el('div', 'browser-aliases', '');
        ((b.aliases) || []).forEach((alias) => {
          aliasesRow.appendChild(el('span', 'browser-alias', alias));
        });
        meta.appendChild(aliasesRow);
        const pathRow = el('div', 'browser-path', '');
        const label = el('span', 'browser-path-label', t('browsers.binary'));
        pathRow.appendChild(label);
        if (b.binaryPath) {
          pathRow.appendChild(el('span',
            'browser-path ' + (b.binaryExists ? 'exists' : 'missing'),
            b.binaryPath));
        } else {
          const tip = b.binaryExists === null ? t('browsers.binary.auto') : t('browsers.binary.inaccessible');
          pathRow.appendChild(el('span', 'browser-path unknown', tip));
        }
        meta.appendChild(pathRow);
        card.appendChild(meta);

        list.appendChild(card);
      });
    } else if (extItems.length === 0) {
      list.appendChild(el('div', 'browsers-empty', t('browsers.none')));
    }
  }

  function setWorkspace(workspace) {
    state.workspace = String(workspace || '').trim();
    writeStore(STORE_WORKSPACE, state.workspace);
    const select = $('workspaceSelect');
    if (select) select.value = state.workspace;
  }

  /**
   * A session's workspace is where its next task should write, so browsing a session adopts
   * it. Only a **known** session says anything: an unknown/empty one leaves the persisted
   * choice alone, because a brand-new session does not imply "temporary".
   */
  function adoptSessionWorkspace(context) {
    setWorkspace(context && context.workspace ? context.workspace : '');
    renderWorkspaceOptions();
  }

  // ---------------------------------------------------------------------------
  // Workspace folder picker
  // ---------------------------------------------------------------------------
  // A page cannot name an absolute local path (neither `<input webkitdirectory>` nor
  // `showDirectoryPicker()` exposes one), so the tree comes from `GET api/system/fs/list`
  // — the backend is the process the task actually runs in.
  const folderPicker = { path: null, parent: null, busy: false };

  function folderDialogOpen() {
    const dialog = $('folderDialog');
    return !!(dialog && dialog.open);
  }

  function setFolderHint(text, isError) {
    const hint = $('folderHint');
    if (!hint) return;
    hint.textContent = text || '';
    hint.style.color = isError ? 'var(--err-fg-soft)' : '';
  }

  function renderFolderEntries(listing) {
    const box = $('folderList');
    clear(box);
    const pathLabel = $('folderPath');
    pathLabel.textContent = listing.path || t('folder.start');
    pathLabel.title = listing.path || '';
    folderPicker.path = listing.path || null;
    folderPicker.parent = listing.parent || null;
    $('folderUpBtn').disabled = !listing.parent;
    // Nothing is "picked" at the roots level: the operator must walk into a folder first.
    $('folderPickBtn').disabled = !listing.path;
    if (listing.error) setFolderHint(listing.error, true);
    else setFolderHint(listing.path ? '' : t('folder.hint.pick'), false);

    const entries = listing.entries || [];
    if (entries.length === 0) {
      const empty = el('div', 'folder-empty', listing.path ? t('folder.empty.sub') : t('folder.empty.roots'));
      box.appendChild(empty);
      return;
    }
    entries.forEach((entry) => {
      const row = el('button', 'folder-row');
      row.type = 'button';
      row.title = entry.path;
      row.appendChild(el('span', '', '📁'));
      row.appendChild(el('span', 'folder-row-name', entry.name));
      row.appendChild(el('span', 'folder-row-go', t('folder.enter')));
      row.addEventListener('click', () => { void loadFolder(entry.path); });
      box.appendChild(row);
    });
  }

  async function loadFolder(path) {
    if (folderPicker.busy) return;
    folderPicker.busy = true;
    const box = $('folderList');
    setFolderHint(t('folder.loading'), false);
    try {
      const query = path ? '?path=' + enc(path) : '';
      const response = await apiFetch('/api/system/fs/list' + query, {}, 10000);
      const body = await response.json().catch(() => null);
      if (!response.ok) {
        const reason = (body && body.error) || ('HTTP ' + response.status);
        setFolderHint(reason, true);
        // Keep the list as-is so a typo in a stale path does not strand the operator.
        if (!box.children.length) void loadFolder('');
        return;
      }
      renderFolderEntries(body || { entries: [] });
    } catch (error) {
      setFolderHint(t('folder.load_failed', { reason: friendlyError(error) }), true);
    } finally {
      folderPicker.busy = false;
    }
  }

  function openFolderPicker(startAt) {
    const dialog = $('folderDialog');
    if (!dialog) return;
    clear($('folderList'));
    setFolderHint(t('folder.loading'), false);
    if (typeof dialog.showModal === 'function') dialog.showModal();
    else dialog.setAttribute('open', '');
    // Resume where the current workspace is; fall back to the roots list.
    void loadFolder(startAt || '');
  }

  function closeFolderPicker() {
    const dialog = $('folderDialog');
    if (!dialog) return;
    if (typeof dialog.close === 'function') dialog.close();
    else dialog.removeAttribute('open');
  }

  function bindFolderPicker() {
    const dialog = $('folderDialog');
    if (!dialog) return;
    $('folderCloseBtn').addEventListener('click', closeFolderPicker);
    $('folderHomeBtn').addEventListener('click', () => { void loadFolder(''); });
    $('folderUpBtn').addEventListener('click', () => {
      if (folderPicker.parent) void loadFolder(folderPicker.parent);
    });
    $('folderPickBtn').addEventListener('click', () => {
      if (!folderPicker.path) return;
      setWorkspace(folderPicker.path);
      renderWorkspaceOptions();
      closeFolderPicker();
      toast(t('workspace.set', { path: folderPicker.path }), 'ok');
    });
    dialog.addEventListener('click', (event) => {
      if (event.target === dialog) closeFolderPicker();
    });
  }

  // ---------------------------------------------------------------------------
  // Deliverable preview: the result names paths, the backend reads them
  // ---------------------------------------------------------------------------
  // "写出的文件" and "工作区" are paths on the backend's disk, which a page cannot open. The
  // console asks instead: `GET api/commands/{id}/files` lists a directory of that task's
  // workspace and `.../file` returns a file's head — both confined to the task by the backend.
  const filePreview = { taskId: null, path: null, parent: null };

  function openFileDialog(title, pathText) {
    const dialog = $('fileDialog');
    if (!dialog) return;
    $('fileTitle').textContent = title;
    setFilePathLabel(pathText);
    setFileHint('', false);
    if (typeof dialog.showModal === 'function') {
      if (!dialog.open) dialog.showModal();
    } else {
      dialog.setAttribute('open', '');
    }
  }

  function closeFileDialog() {
    const dialog = $('fileDialog');
    if (!dialog) return;
    if (typeof dialog.close === 'function') dialog.close();
    else dialog.removeAttribute('open');
  }

  function setFilePathLabel(path) {
    const label = $('filePath');
    if (!label) return;
    label.textContent = path || '—';
    label.title = path || '';
  }

  function setFileHint(text, isError) {
    const hint = $('fileHint');
    if (!hint) return;
    hint.textContent = text || '';
    hint.style.color = isError ? 'var(--err-fg-soft)' : '';
  }

  /** A short size for the hint line (`2.1 KB`), so a big file says so before it is opened. */
  function formatBytes(bytes) {
    const value = Number(bytes) || 0;
    if (value < 1024) return value + ' B';
    if (value < 1024 * 1024) return (value / 1024).toFixed(1) + ' KB';
    return (value / (1024 * 1024)).toFixed(1) + ' MB';
  }

  /** The leaf name of a path, for a dialog title when the backend has not answered yet. */
  function pathLeafName(path) {
    const parts = String(path || '').split(/[\\/]/).filter(Boolean);
    return parts.length ? parts[parts.length - 1] : String(path || '');
  }

  /** Open the preview at a directory of [taskId]'s workspace (a blank path = the workspace). */
  async function openTaskDir(taskId, path) {
    filePreview.taskId = taskId || state.viewingTaskId || state.taskId;
    openFileDialog(t('file.title.dir'), path || '');
    await loadTaskDir(path || '');
  }

  /** Open the preview on one file of [taskId]'s workspace. */
  async function openTaskFile(taskId, path) {
    filePreview.taskId = taskId || state.viewingTaskId || state.taskId;
    openFileDialog(pathLeafName(path), path);
    await loadTaskFile(path);
  }

  async function loadTaskDir(path) {
    const body = $('fileBody');
    clear(body);
    body.appendChild(el('div', 'folder-empty', t('file.loading')));
    setFileHint('', false);
    const query = path ? '?path=' + enc(path) : '';
    try {
      const listing = await apiJson('/api/commands/' + enc(filePreview.taskId) + '/files' + query, {}, 15000);
      renderTaskDir(listing || {}, path);
    } catch (error) {
      const reason = (error instanceof ApiError && error.message) || friendlyError(error);
      clear(body);
      body.appendChild(el('div', 'folder-empty', t('file.failed', { reason })));
      setFileHint(reason, true);
    }
  }

  async function loadTaskFile(path) {
    const body = $('fileBody');
    clear(body);
    body.appendChild(el('div', 'folder-empty', t('file.loading')));
    setFileHint('', false);
    try {
      const content = await apiJson(
        '/api/commands/' + enc(filePreview.taskId) + '/file?path=' + enc(path), {}, 20000) || {};
      renderTaskFile(content, path);
    } catch (error) {
      const reason = (error instanceof ApiError && error.message) || friendlyError(error);
      clear(body);
      body.appendChild(el('div', 'folder-empty', t('file.failed', { reason })));
      setFileHint(reason, true);
    }
  }

  function renderTaskDir(listing, requested) {
    const body = $('fileBody');
    clear(body);
    const dirPath = listing.path || requested || '';
    filePreview.mode = 'dir';
    filePreview.path = dirPath;
    filePreview.parent = listing.parent || null;
    $('fileTitle').textContent = t('file.title.dir');
    setFilePathLabel(dirPath);
    $('fileUpBtn').disabled = !listing.parent;

    const entries = listing.entries || [];
    if (!entries.length) {
      body.appendChild(el('div', 'folder-empty', t('file.empty')));
      return;
    }
    const list = el('div', 'file-list');
    entries.forEach((entry) => {
      const row = el('button', 'folder-row');
      row.type = 'button';
      row.title = entry.path;
      row.appendChild(el('span', '', entry.dir ? '📁' : '📄'));
      row.appendChild(el('span', 'folder-row-name', entry.name));
      row.appendChild(el('span', 'folder-row-go', entry.dir ? t('folder.enter') : t('file.open')));
      row.addEventListener('click', () => {
        if (entry.dir) void loadTaskDir(entry.path);
        else void openTaskFile(filePreview.taskId, entry.path);
      });
      list.appendChild(row);
    });
    body.appendChild(list);
  }

  function renderTaskFile(content, requested) {
    const body = $('fileBody');
    clear(body);
    filePreview.mode = 'file';
    filePreview.path = content.path || requested || '';
    filePreview.parent = content.parent || null;
    $('fileTitle').textContent = content.name || pathLeafName(requested);
    setFilePathLabel(filePreview.path);
    $('fileUpBtn').disabled = !content.parent;

    if (content.binary) {
      body.appendChild(el('div', 'folder-empty', t('file.binary')));
      setFileHint(formatBytes(content.bytes), false);
      return;
    }
    const pre = el('pre', 'file-text');
    pre.textContent = content.text || '';
    body.appendChild(pre);
    setFileHint(content.truncated
      ? t('file.truncated', { size: formatBytes(content.bytes) })
      : formatBytes(content.bytes), false);
  }

  function bindFilePreview() {
    const dialog = $('fileDialog');
    if (!dialog) return;
    $('fileCloseBtn').addEventListener('click', closeFileDialog);
    $('fileUpBtn').addEventListener('click', () => {
      if (filePreview.parent) void loadTaskDir(filePreview.parent);
    });
    $('fileCopyBtn').addEventListener('click', async () => {
      const path = filePreview.path || '';
      if (!path) return;
      toast((await copyText(path)) ? t('result.path_copied') : t('copy.failed'), 'ok');
    });
    dialog.addEventListener('click', (event) => {
      if (event.target === dialog) closeFileDialog();
    });
  }

  /** The composer shows which session the next task joins (it is also in the sidebar). */
  function syncComposerSession() {
    const label = $('composerSession');
    if (label) label.textContent = t('session.label', { name: sessionDisplayName(state.session) });
  }

  /**
   * Two composer modes, matching the reference layout: centered in the work area while the
   * page is idle, docked to the bottom once there is a run to look at.
   */
  function setComposerDocked(docked) {
    document.body.classList.toggle('composer-docked', !!docked);
  }

  /**
   * Mark whether the session in view is brand-new. The workspace picker belongs to session
   * creation only: an existing session already writes where it always wrote, so the picker
   * (and its refresh button) must not be offered there.
   */
  function setSessionNew(isNew) {
    const next = !!isNew;
    state.sessionNew = next;
    document.body.classList.toggle('session-new', next);
  }

  function toggleWorkspaceGroup(groupId) {
    if (!groupId) return;
    state.sidebarGroups[groupId] = !state.sidebarGroups[groupId];
    writeSidebarPrefs();
    renderSessionTree();
  }

  /** A short, stable label for a session id; the full id stays in the tooltip. */
  function shortSessionName(sessionId) {
    const id = String(sessionId || '');
    if (id.length <= 22) return id;
    return id.slice(0, 12) + '…' + id.slice(-4);
  }

  /** The label the sidebar shows: the backend's anonymous pool gets a readable name. */
  function sessionDisplayName(sessionId) {
    const id = String(sessionId || '');
    if (id === 'DEFAULT') return t('session.default');
    return shortSessionName(id);
  }

  function fmtRelative(ms) {
    const value = Number(ms) || 0;
    if (!value) return t('session.time_unknown');
    const delta = Math.max(0, Date.now() - value);
    if (delta < 60000) return t('time.just_now');
    if (delta < 3600000) return t('time.minutes_ago', { count: Math.floor(delta / 60000) });
    if (delta < 86400000) return t('time.hours_ago', { count: Math.floor(delta / 3600000) });
    return t('time.days_ago', { count: Math.floor(delta / 86400000) });
  }

  /** Task status word the page already knows how to label (`statusText`). */
  function taskWord(task) {
    if (!task) return 'unknown';
    if (task.status === 'done') {
      if (task.cancelled) return 'cancelled';
      return Number(task.statusCode) === 200 ? 'done' : 'failed';
    }
    if (task.status === 'created') return 'queued';
    if (task.status === 'in_progress') return 'running';
    return 'unknown';
  }

  function taskBadgeKind(word) {
    return { done: 'ok', failed: 'err', running: 'busy', queued: '', cancelled: 'warn' }[word] || '';
  }

  function renderSessionTree() {
    const tree = $('sessionTree');
    if (!tree) return;
    const scrollTop = tree.scrollTop;
    clear(tree);
    const groups = (state.sessionTree && state.sessionTree.workspaces) || [];
    if (!groups.length) {
      const empty = $('sidebarEmpty');
      if (empty) {
        empty.textContent = t('sidebar.empty_detail');
        show(empty, true);
      }
      return;
    }
    const empty = $('sidebarEmpty');
    if (empty) show(empty, false);
    groups.forEach((group) => {
      const folded = !!state.sidebarGroups[group.id];
      const wrap = el('div', 'ws-group' + (folded ? ' collapsed' : ''));
      const head = el('button', 'ws-head');
      head.type = 'button';
      head.title = group.temporary
        ? t('sidebar.ws.temporary_hint')
        : t('sidebar.ws.title', { path: group.path || group.name });
      head.appendChild(el('span', 'chev', '▾'));
      head.appendChild(el('span', 'ws-name', group.name));
      head.appendChild(el('span', 'ws-badge', String(group.sessions.length)));
      head.addEventListener('click', () => toggleWorkspaceGroup(group.id));
      wrap.appendChild(head);
      if (group.path) {
        const path = el('div', 'ws-path mono', group.path);
        path.title = group.path;
        wrap.appendChild(path);
      }
      const body = el('div', 'ws-body');
      sessionRowsFor(group).forEach((session) => body.appendChild(sessionRow(session)));
      if ((group.sessions || []).length > SIDEBAR_SESSION_LIMIT) {
        const expanded = sessionsExpanded(group);
        const hidden = group.sessions.length - SIDEBAR_SESSION_LIMIT;
        const more = el('button', 'ws-more');
        more.type = 'button';
        more.textContent = expanded
          ? t('sidebar.sessions.less')
          : t('sidebar.sessions.more', { count: hidden });
        more.setAttribute('aria-expanded', expanded ? 'true' : 'false');
        more.addEventListener('click', () => toggleSessionOverflow(group));
        body.appendChild(more);
      }
      wrap.appendChild(body);
      tree.appendChild(wrap);
    });
    // Paging through a long list must survive the 15s refresh.
    tree.scrollTop = scrollTop;
    // Rebuild the dot rail — active session/task info may have just changed.
    renderTaskNav();
  }

  /** Whether a group shows every session or only the newest [SIDEBAR_SESSION_LIMIT]. */
  function sessionsExpanded(group) {
    const pref = (state.sidebarExpanded || {})[group.id];
    if (pref === true || pref === false) return pref;
    // Never hide the session the operator is looking at behind the toggle.
    const index = (group.sessions || []).findIndex((session) => session.sessionId === state.session);
    return index >= SIDEBAR_SESSION_LIMIT;
  }

  /** The rows a group renders: every session when expanded, else the newest ones. */
  function sessionRowsFor(group) {
    const sessions = group.sessions || [];
    return sessionsExpanded(group) ? sessions : sessions.slice(0, SIDEBAR_SESSION_LIMIT);
  }

  function toggleSessionOverflow(group) {
    // Store the explicit choice so it survives the refresh, including "collapse" while the
    // active session sits beyond the limit (an auto-expanded group would otherwise ignore it).
    state.sidebarExpanded[group.id] = !sessionsExpanded(group);
    writeSidebarPrefs();
    renderSessionTree();
  }

  /** The friendly name of a session: the **first (oldest)** task in that session, once
   *  its model-written title lands. If a session has never titled a task we fall back to
   *  the oldest instruction text and only then to the very newest task — but the intent is
   *  that a session keeps its first task's name forever, even as follow-up tasks land. */
  function sessionTaskLabel(session) {
    if (!session) return '';
    const tasks = session.tasks || [];
    // Walk the whole list, find the first task that already has a title written by the
    // model — earliest to claim a title wins permanently. If none are titled yet, fall
    // back to the oldest instruction and then to whatever sits in lastTask.
    let firstTitled = null;
    for (let i = tasks.length - 1; i >= 0; i--) {
      const t = tasks[i];
      if (t && t.title && t.title.trim()) { firstTitled = t; break; }
    }
    if (firstTitled) return shorten(firstTitled.title, 60);
    const oldestInstruction = tasks.length ? tasks[tasks.length - 1].instruction : null;
    if (oldestInstruction) return shorten(oldestInstruction, 60);
    const last = session.lastTask || (tasks[0] || null);
    if (!last) return '';
    return shorten(last.title || last.instruction || '', 60);
  }

  function sessionRow(session) {
    const active = session.sessionId === state.session;
    const row = el('button', 'sess' + (active ? ' active' : ''));
    row.type = 'button';
    row.setAttribute('role', 'treeitem');
    const label = sessionTaskLabel(session);
    // The session id stays reachable, but the row is named by what the session ran.
    row.title = label ? label + '\n' + t('session.label', { name: session.sessionId }) : session.sessionId;
    const top = el('div', 'sess-top');
    const dotClass = session.running ? ' running' : (session.live ? ' live' : '');
    top.appendChild(el('span', 'sess-dot' + dotClass));
    top.appendChild(el('span', 'sess-name' + (label ? ' friendly' : ''), label || sessionDisplayName(session.sessionId)));
    if (active) top.appendChild(el('span', 'sess-now', t('session.current')));
    row.appendChild(top);
    const meta = [];
    if (session.taskCount) meta.push(t('session.task_count', { count: session.taskCount }));
    else meta.push(t('run.no_task'));
    if (session.turnCount) meta.push(t('session.turn_count', { count: session.turnCount }));
    if (session.running) meta.push(t('status.running'));
    meta.push(fmtRelative(session.lastActivity));
    row.appendChild(el('div', 'sess-meta', meta.join(' · ')));
    row.addEventListener('click', () => switchSession(session.sessionId));
    return row;
  }

  /**
   * Read the workspace → session tree.
   *
   * @param force true bypasses the backend's short reuse cache (the refresh button).
   */
  async function loadSessions(force) {
    const button = $('sidebarRefresh');
    if (button) button.classList.add('spin');
    try {
      const view = await apiJson('/api/agent/sessions' + (force ? '?refresh=true' : ''), {}, 10000);
      // `generatedAt` changes on every response; only the tree itself may trigger a rebuild.
      const signature = JSON.stringify((view && view.workspaces) || []);
      state.sessionTree = view;
      // The dialog's workspace picker is fed by the same tree; refreshing the tree must not
      // leave the picker offering a directory that no longer exists.
      renderWorkspaceOptions();
      // A poll that changed nothing must not rebuild the DOM: re-rendering every 15s threw
      // away focus and the tree's scroll position for no visible gain.
      if (signature !== state.sessionTreeSignature) {
        state.sessionTreeSignature = signature;
        renderSessionTree();
      }
    } catch (error) {
      const empty = $('sidebarEmpty');
      if (empty) {
        empty.textContent = t('sidebar.unavailable', { reason: friendlyError(error) });
        show(empty, true);
      }
    } finally {
      if (button) button.classList.remove('spin');
    }
  }

  /**
   * Switch the page to another session: the URL, the composer and the run panel all
   * follow, then the session's context is restored into the run panel. A running task
   * belongs to the session that started it, so switching is refused while it runs — the
   * same rule the settings dialog uses.
   */
  function switchSession(sessionId) {
    if (!sessionId) return;
    if (state.running) {
      toast(t('session.busy_switch'), 'warn');
      return;
    }
    const changed = sessionId !== state.session;
    state.session = sessionId;
    // Switching to a listed session means it already exists: hide the picker immediately and
    // let the context load confirm it (an empty one flips back to "new" on its 404).
    setSessionNew(false);
    syncComposerSession();
    resetRunUi();
    // A session view is a run view: the composer docks so the transcript gets the space.
    setComposerDocked(true);
    syncUrl();
    renderSessionTree();
    if (changed) void probeBackend(true);
    // Clicking a session in the sidebar means "continue where this session stopped": the
    // run panel opens that session's newest task instead of an empty transcript view.
    void loadSessionContext(sessionId, { openLatest: true });
  }

  async function startNewSession() {
    if (state.running) { toast(t('session.busy_new'), 'warn'); return; }
    state.session = newSessionId();
    // A brand-new session is the one place a workspace can still be chosen.
    setSessionNew(true);
    syncComposerSession();
    resetRunUi();
    // A brand-new session has no ManagedSession yet — no browser chip to show.
    hideBrowserInfo();
    // A brand-new session has nothing to show, so the page returns to its idle shape.
    setComposerDocked(false);
    syncUrl();
    void probeBackend(true);
    renderSessionTree();
    void loadSessions(false);
    toast(t('session.created', { id: state.session }), 'ok');
  }

  /**
   * Restore one session's context into the run panel.
   *
   * What is restored is what the session actually remembers: the conversation turns the
   * next task would inherit, plus the task rows (id, status, workspace, files) so a
   * finished task's result is still reachable and a running one can be followed.
   *
   * @param sessionId the session to restore
   * @param options.openLatest when true, the session's newest task is opened in the run
   *   panel instead of leaving the transcript on screen (a sidebar click means "show me
   *   where this session got to", not "show me its history list")
   * @return the session context, or `null` when it is unknown/unreadable
   */
  async function loadSessionContext(sessionId, options) {
    if (!sessionId) return null;
    setRunPill('idle');
    setLiveNote(t('session.restoring', { name: shortSessionName(sessionId) }));
    try {
      const context = await apiJson('/api/agent/sessions/' + enc(sessionId) + '/context', {}, 10000);
      if (state.session !== sessionId) return null;
      // The session exists, so its workspace is settled: no picker in the composer.
      setSessionNew(false);
      // Where this session writes is where its next task should write: the dialog select and
      // the composer chip follow the session the operator just opened.
      adoptSessionWorkspace(context);
      // How this session connects to its browser — live only while the backend still has
      // the in-memory ManagedSession (it survives restarts for a transcript, not for a driver).
      renderBrowserInfo(context.browser || null);
      const latest = (options && options.openLatest) ? (context.tasks || [])[0] : null;
      if (latest) {
        // The task list is newest-first, so this is the run the session ended on. Loading it
        // also puts its id in the URL, which is what a refresh restores. The transcript view
        // is skipped rather than built and immediately replaced (a 400-turn session would
        // otherwise render every turn row for nothing).
        await loadExistingTask(latest.id);
      } else {
        renderSessionContext(context);
      }
      return context;
    } catch (error) {
      // No live ManagedSession → no browser chip to show.
      hideBrowserInfo();
      if (error instanceof ApiError && error.status === 404) {
        // Nothing to restore yet: keep the friendly empty state instead of replacing it with
        // a lone divider, and say which session the next task will join.
        setSessionNew(true);
        setLiveNote(t('session.empty_restore', { name: shortSessionName(sessionId) }));
      } else {
        setLiveNote(t('session.restore_failed', { reason: friendlyError(error) }), true);
      }
      return null;
    }
  }

  /** Icon per session kind + browser family — deliberately small, lives in a chip. */
  function browserChipIcon(browser) {
    // Kind overrides: attached methods get their own glyph so the chip reads without text
    if (browser.kind === 'EXTENSION_ATTACHED') return '🧩';
    if (browser.kind === 'CDP_ATTACHED') return '🔌';
    if (browser.kind === 'SWARM') return '🐝';
    // BROWSER4_LAUNCHED: pick icon from the actual browser family
    const fam = (browser.browserFamily || '').toLowerCase();
    if (fam.includes('edge'))   return '🟩';
    if (fam.includes('brave'))  return '🦁';
    if (fam.includes('chrome')) return '🟦';
    if (fam.includes('firefox')) return '🦊';
    if (fam.includes('safari')) return '🧭';
    if (fam.includes('chromium-other')) return '🌐';
    return '🌐';
  }

  /** Localized short label for the connection method shown inside the chip. */
  function browserMethodLabel(kind) {
    switch (kind) {
      case 'BROWSER4_LAUNCHED':   return t('browser.info.launched');
      case 'CDP_ATTACHED':        return t('browser.info.cdp');
      case 'EXTENSION_ATTACHED':  return t('browser.info.extension');
      case 'SWARM':               return t('browser.info.swarm');
      default:                    return kind || '';
    }
  }

  /** Short browser name + version for the right half of the chip. */
  function browserTargetText(browser) {
    const name = browser.browserName || browser.browserFamily || t('browser.info.browser_unknown');
    const ver = browser.browserVersion ? (' ' + browser.browserVersion.split('.').slice(0, 2).join('.')) : '';
    return name + ver;
  }

  /**
   * Show or hide the browser-connection chip in the top bar.
   *
   * Called from [loadSessionContext] when the backend returns a browser object,
   * and from session/new/backend-disconnect paths where the chip must be hidden
   * (there is no live ManagedSession to describe).
   */
  function renderBrowserInfo(browser) {
    const chip = $('browserInfoChip');
    if (!chip) return;
    if (!browser) { chip.classList.add('hidden'); return; }
    const icon = $('browserInfoIcon');
    const method = $('browserInfoMethod');
    const target = $('browserInfoTarget');
    if (icon)   icon.textContent = browserChipIcon(browser);
    if (method) method.textContent = browserMethodLabel(browser.kind);
    if (target) target.textContent = browserTargetText(browser);
    // data-attrs drive CSS colour variants and ::after display-mode suffixes
    chip.dataset.kind = browser.kind || '';
    chip.dataset.display = browser.displayMode || '';
    // Hover title: full picture — method, actual browser, why this method
    chip.title = t('browser.info.chip_title', {
      method: browser.connectMethod,
      target: browserTargetText(browser),
      reason: browser.reason,
    });
    chip.classList.remove('hidden');
  }

  /** Hide the browser chip — session switching, 404, backend down, etc. */
  function hideBrowserInfo() {
    const chip = $('browserInfoChip');
    if (chip) chip.classList.add('hidden');
  }

  function renderSessionContext(context) {
    // A restored session is a read-only transcript until the operator submits again: drop
    // every trace of the previous run (followers, seen events, tool rows) first.
    resetRunUi();
    setComposerDocked(true);
    clear($('steps'));
    const runningTask = (context.tasks || []).find((task) => ['created', 'in_progress'].includes(task.status));
    setRunPill('idle');
    hideEmptyState();

    const head = el('div', 'restore-head');
    head.appendChild(el('span', 'restore-title', context.workspace
      ? t('restore.workspace', { path: context.workspace })
      : t('workspace.temporary')));
    if (context.temporary) head.appendChild(badge(t('restore.temporary_badge'), 'info'));
    head.appendChild(badge(t('session.task_count', { count: context.taskCount || 0 })));
    if (context.turnCount) head.appendChild(badge(t('session.turn_count', { count: context.turnCount || 0 })));
    if (context.compressed) head.appendChild(badge(t('restore.compressed'), 'info'));
    const actions = el('div', 'restore-actions');
    const newest = (context.tasks || [])[0];
    if (newest) {
      const view = el('button', 'btn small', runningTask ? t('restore.follow_running') : t('restore.view_latest'));
      view.type = 'button';
      view.addEventListener('click', () => { void loadExistingTask(newest.id); });
      actions.appendChild(view);
    }
    const resume = el('button', 'btn small ghost', t('restore.continue'));
    resume.type = 'button';
    resume.addEventListener('click', () => { $('taskInput').focus(); });
    actions.appendChild(resume);
    head.appendChild(actions);
    $('steps').appendChild(head);

    const turns = context.turns || [];
    addDivider((turns.length ? t('restore.turns', { count: turns.length }) : t('restore.turns.none'))
      + (context.turnsTruncated ? t('restore.turns.truncated') : ''));
    turns.forEach((turn) => addTurnRow(turn));

    const tasks = context.tasks || [];
    if (tasks.length) {
      addDivider(t('restore.tasks', { count: tasks.length }) + (runningTask ? t('restore.tasks.running') : ''));
      tasks.forEach((task) => addTaskRow(task));
    }
    updateStepCount();
    setLiveNote(context.temporary ? t('restore.note_temporary') : t('restore.note'));
  }

  function turnLabel(role) {
    return {
      task: t('turn.task'), model: t('turn.model'), tool: t('turn.tool'),
      result: t('turn.result'), user: t('turn.user'), outcome: t('turn.outcome'),
    }[role] || (role || t('turn.record'));
  }

  function turnIcon(role) {
    return { task: '🎯', model: '💬', tool: '🔧', result: '↩', user: '🗣', outcome: '🏁' }[role] || '•';
  }

  function addTurnRow(turn) {
    const role = String((turn && turn.role) || '');
    // Every turn is shown: the point of restoring the session is to see the context the
    // next task inherits, not a filtered summary of it (the turns are already one bounded
    // line each).
    const row = el('div', 'step turn');
    row.appendChild(el('div', 'step-icon', turnIcon(role)));
    const content = el('div', 'step-content');
    const top = el('div', 'step-top');
    top.appendChild(el('span', 'turn-role ' + role, turnLabel(role)));
    content.appendChild(top);
    content.appendChild(el('div', 'turn-text', (turn && turn.text) || ''));
    row.appendChild(content);
    appendRow(row);
  }

  function addTaskRow(task) {
    const word = taskWord(task);
    const row = el('div', 'step');
    row.appendChild(el('div', 'step-icon', '📌'));
    const content = el('div', 'step-content');
    const top = el('div', 'step-top');
    // The model's title names the row; the instruction it stands for is on hover.
    const open = el('button', 'linkbtn', shorten(task.title || task.instruction || task.id, 120));
    open.type = 'button';
    open.title = (task.title && task.instruction ? task.instruction + '\n' : '') + t('task.open', { id: task.id });
    open.addEventListener('click', () => { void loadExistingTask(task.id); });
    top.appendChild(open);
    const badges = el('span', 'step-badges');
    badges.appendChild(badge(statusText(word), taskBadgeKind(word)));
    top.appendChild(badges);
    content.appendChild(top);
    const details = [];
    if (task.workspace) details.push(task.workspace + (task.workspaceExplicit ? '' : t('task.temp_dir')));
    if (task.filesChanged) details.push(t('task.file_count', { count: task.filesChanged }));
    if (task.finishedAt) details.push(t('task.finished_at', { time: fmtRelative(task.finishedAt) }));
    else if (task.lastActivity) details.push(fmtRelative(task.lastActivity));
    content.appendChild(el('div', 'step-detail mono', details.join(' · ')));
    row.appendChild(content);
    row.appendChild(el('time', 'step-time mono', fmtClock(task.lastActivity)));
    appendRow(row);
  }

  // ---------------------------------------------------------------------------
  // Init
  // ---------------------------------------------------------------------------
  function newSessionId() {
    const bytes = new Uint8Array(4);
    if (window.crypto && window.crypto.getRandomValues) window.crypto.getRandomValues(bytes);
    else for (let i = 0; i < bytes.length; i += 1) bytes[i] = Math.floor(Math.random() * 256);
    return 'web-' + Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join('');
  }

  function readInitialState() {
    const params = new URLSearchParams(location.search);
    const storedBackend = readStore(STORE_BACKEND);
    // A page served by a backend talks to that backend unless ?backend= says
    // otherwise; a stored choice must not outlive the server it was made against.
    state.backend = (params.get('backend') || (SAME_ORIGIN ? location.origin : storedBackend) || DEFAULT_BACKEND)
      .replace(/\/+$/, '');
    // The session lives in the URL, not in localStorage: a page opened without `?session=`
    // starts a new conversation, so the showcase's "去运行" link and a plain agent.html
    // address no longer inherit whichever session was last used. A refresh still restores
    // the same session because the generated id is stamped into the address bar below.
    const freshSession = !(params.get('session') || params.get('s'));
    state.session = params.get('session') || params.get('s') || newSessionId();
    // The workspace the next task runs in: remembered across visits, `''` for the default.
    state.workspace = readStore(STORE_WORKSPACE) || '';

    // `?task=` opens a task started elsewhere (the terminal prints it); the settings dialog
    // no longer carries an input for it, so the URL is the one way in.
    const taskParam = params.get('task');
    // `?prompt=` carries a task text handed over from the showcase page: the composer is
    // prefilled instead of the reader copying the prompt by hand. Drop it from the address
    // bar afterwards so a refresh restores the (now editable) draft rather than resetting it.
    const promptParam = params.get('prompt');
    // Stamp the generated session id into the address bar, so a refresh reopens this
    // conversation instead of starting yet another one. `?task=` / `?backend=` are left alone:
    // loadExistingTask owns the task parameter once it has read the task.
    if (freshSession) params.set('session', state.session);
    if (promptParam) params.delete('prompt');
    if (freshSession || promptParam) {
      const query = params.toString();
      try {
        history.replaceState(null, '', location.pathname + (query ? '?' + query : ''));
      } catch (ignored) { /* file:// — the composer is still prefilled */ }
    }
    return { taskParam, promptParam, freshSession };
  }

  function bindEvents() {
    $('submitBtn').addEventListener('click', () => {
      // The button is the stop control while a task runs with nothing staged to send.
      if (state.running && !($('taskInput').value || '').trim()) { void cancelTask(); return; }
      void submitTask();
    });

    const input = $('taskInput');
    input.addEventListener('input', () => { autoGrow(); syncSubmitButton(); saveComposerDraft(); });
    input.addEventListener('keydown', (event) => {
      if (event.isComposing) return;
      if (event.key !== 'Enter') return;
      event.preventDefault();
      void submitTask();
    });
    $('examples').addEventListener('click', (event) => {
      const button = event.target.closest('.ex');
      if (!button) return;
      $('taskInput').value = button.dataset.task || '';
      autoGrow();
      $('taskInput').focus();
    });

    $('cancelBtn').addEventListener('click', cancelTask);
    $('followupToggle').addEventListener('change', () => { syncFollowupMode(true); });

    $('runToggle').addEventListener('click', () => {
      // The big header toggle on the run panel is how the reader "peeks at the process":
      // it flips the durable minimal preference, not the transient collapsed class.
      setRunMinimal(!state.runMinimal);
    });

    const toggleRunMinimalBtn = $('toggleRunMinimalBtn');
    if (toggleRunMinimalBtn) {
      toggleRunMinimalBtn.addEventListener('click', () => { setRunMinimal(!state.runMinimal); });
    }

    const minComposerBtn = $('minComposerBtn');
    if (minComposerBtn) {
      minComposerBtn.addEventListener('click', () => {
        setComposerMinimized(!state.composerMinimized);
        // Restore focus into the input so the user can keep typing after re-expanding.
        if (!state.composerMinimized) $('taskInput').focus();
      });
    }

    // The live view is fixed: the intent lines are the story, each one folds its own tool
    // calls, technical rows stay hidden and the log follows the run while the reader is at
    // the bottom. The settings dialog therefore carries only the model, the reasoning
    // effort and the appearance.

    // ---- task-scoped LLM overrides (model / effort) ----
    // There is no provider picker: each model lives in a `<optgroup>` labelled with its
    // provider; the option value carries `provider|model`, so picking a model also
    // decides the provider.  Both selects persist per browser.
    // The same pair exists twice — in the composer, and in the settings dialog, which is
    // the only place to reach it while a task runs (the composer hides its pickers then).
    // One apply helper writes both mirrors and storage, so they never disagree.
    // The option value format (`provider|model`, `parseModelPick`) is defined at
    // script scope, next to the submit path that reads it.

    /** Build the value stored on an option: `provider|model`. */
    function modelPickValue(provider, model) { return provider + MODEL_PICK_SEP + model; }

    /** Rebuild a model dropdown: one `<optgroup>` per provider, first model marked ⭐. */
    function fillModelSelect(select) {
      const previous = select.value || '';
      clear(select);
      const fallback = el('option', '', t('llm.default'));
      fallback.value = '';
      select.appendChild(fallback);
      Object.keys(PROVIDER_MODELS).forEach((key) => {
        const group = document.createElement('optgroup');
        group.label = providerLabel(key);
        PROVIDER_MODELS[key].forEach((name, idx) => {
          const opt = document.createElement('option');
          opt.value = modelPickValue(key, name);
          opt.textContent = idx === 0 ? name + '  ⭐' : name;
          if (idx === 0) opt.title = t('llm.model.recommended', { provider: providerLabel(key) });
          group.appendChild(opt);
        });
        select.appendChild(group);
      });
      if (previous) select.value = previous;
    }

    /** Fill a reasoning-effort dropdown from the one shared option list. */
    function fillEffortSelect(select) {
      const previous = select.value || '';
      clear(select);
      EFFORT_OPTIONS.forEach(([value, key]) => {
        const opt = el('option', '', t(key));
        opt.value = value;
        select.appendChild(opt);
      });
      if (previous) select.value = previous;
    }

    fillModelSelect($('modelSelect'));
    fillModelSelect($('settingsModelSelect'));
    fillEffortSelect($('effortSelect'));
    fillEffortSelect($('settingsEffortSelect'));

    /** Show/hide each wrap's ✕ button based on whether its select has a value. */
    function syncPickClears() {
      document.querySelectorAll('.llm-pick-wrap').forEach((wrap) => {
        const sel = wrap.querySelector('select');
        if (!sel) return;
        wrap.classList.toggle('has-value', !!sel.value);
      });
    }

    // A stored pick may be a bare model name from before the dropdown gained optgroups;
    // match it back to its provider so the select still lands on the right row.
    function restoreModelPick(stored) {
      const raw = (stored || '').trim();
      if (!raw) return '';
      if (raw.indexOf(MODEL_PICK_SEP) >= 0) return raw;
      for (const key of Object.keys(PROVIDER_MODELS)) {
        if (PROVIDER_MODELS[key].indexOf(raw) >= 0) return modelPickValue(key, raw);
      }
      return '';
    }

    /**
     * Write a model pick (`provider|model`, `''` = backend default) to the composer's
     * picker, the settings dialog's picker and storage.  Assigning `.value` fires no
     * `change`, so the two mirrors cannot loop through their listeners.
     */
    function applyModelPick(raw) {
      const value = raw || '';
      $('modelSelect').value = value;
      $('settingsModelSelect').value = value;
      writeStore(STORE_MODEL, value);
      syncPickClears();
    }

    /** Write a reasoning-effort choice to both pickers and storage. */
    function applyEffortPick(raw) {
      const value = raw || '';
      $('effortSelect').value = value;
      $('settingsEffortSelect').value = value;
      writeStore(STORE_EFFORT, value);
      syncPickClears();
    }

    applyModelPick(restoreModelPick(readStore(STORE_MODEL) || ''));
    applyEffortPick(readStore(STORE_EFFORT) || '');

    // ---- missing API key hint ----
    // The picker offers every provider's models, but only a provider whose key is
    // configured can actually run: the task-scoped override sends `providerName`, so
    // the backend does NOT fall back to another configured provider.  The report that
    // answers "which provider has a key?" is `GET /api/doctor/llm-status`; it is cached
    // per page and its failure is silent — a hint must never block a pick.
    let llmStatusCache = null;
    let llmStatusAt = 0;
    let llmStatusPromise = null;
    /** The report is a few hundred bytes; a short TTL picks up a key added without a reload. */
    const LLM_STATUS_TTL_MS = 60000;

    /** Read the backend's per-provider key status. Resolves `null` when unreachable. */
    function loadLlmStatus() {
      if (llmStatusCache && Date.now() - llmStatusAt < LLM_STATUS_TTL_MS) {
        return Promise.resolve(llmStatusCache);
      }
      if (llmStatusPromise) return llmStatusPromise;
      llmStatusPromise = apiJson('/api/doctor/llm-status', null, 15000)
        .then((status) => { llmStatusCache = status; llmStatusAt = Date.now(); return status; })
        .catch(() => llmStatusCache)
        .finally(() => { llmStatusPromise = null; });
      return llmStatusPromise;
    }

    /**
     * Whether [provider] has a usable key, per the backend report.
     * @returns {boolean|null} `null` when the report cannot answer (older backend,
     *          unknown provider, unreachable service) — the caller stays silent then.
     */
    function providerKeyConfigured(status, provider) {
      if (!status) return null;
      // A scripted test LLM needs no provider key at all.
      if (status.detectedVia === 'test_file_backed') return true;
      if (!Array.isArray(status.providers)) return null;
      const entry = status.providers.find((p) => p && p.provider === provider);
      return entry ? !!entry.configured : null;
    }

    /** The canonical key name to name in the hint (fallback: `<PROVIDER>_API_KEY`). */
    function providerKeyName(status, provider) {
      const list = (status && Array.isArray(status.providers)) ? status.providers : [];
      const entry = list.find((p) => p && p.provider === provider);
      return (entry && entry.apiKeyName) || (provider || '').toUpperCase() + '_API_KEY';
    }

    /** Raise the hint dialog for a pick whose provider has no key. */
    function showApiKeyHint(pick, status) {
      const dialog = $('apiKeyDialog');
      if (!dialog) return;

      const line = $('apiKeyLine');
      clear(line);
      line.appendChild(document.createTextNode(t('apikey.line.prefix')));
      line.appendChild(el('b', '', pick.model));
      line.appendChild(document.createTextNode(t('apikey.line.suffix', { provider: providerLabel(pick.provider) })));

      const enabledPath = (status.configFile && (status.configFile.enabledPathDisplay ||
        status.configFile.enabledPath)) || '';
      const how = $('apiKeyHow');
      clear(how);
      how.appendChild(document.createTextNode(t('apikey.how.env')));
      how.appendChild(el('code', '', providerKeyName(status, pick.provider)));
      how.appendChild(document.createTextNode(t('apikey.how.after_env')));
      how.appendChild(el('code', '', enabledPath || t('apikey.how.config_dir')));
      how.appendChild(document.createTextNode(t('apikey.how.write')));
      how.appendChild(el('code', '', pick.provider + '.api.key=…'));
      how.appendChild(document.createTextNode(t('apikey.how.end')));

      if (typeof dialog.showModal === 'function') dialog.showModal();
      else dialog.setAttribute('open', '');
    }

    /** Warn when the picked model's provider has no key. */
    async function warnIfProviderKeyMissing(pick) {
      if (!pick.model || !pick.provider) return;
      const status = await loadLlmStatus();
      if (providerKeyConfigured(status, pick.provider) !== false) return;
      showApiKeyHint(pick, status);
    }

    // Prefetch so a pick answers instantly; a failure is ignored (hint stays off).
    void loadLlmStatus();

    /** A model chosen in either picker: persist it, announce it, warn about a missing key. */
    function changeModel(raw) {
      applyModelPick(raw);
      const pick = parseModelPick(raw || '');
      if (pick.model) {
        toast(t('llm.toast.model', { provider: providerLabel(pick.provider), model: pick.model }), 'ok');
        void warnIfProviderKeyMissing(pick);
      }
    }
    /** A reasoning-effort choice made in either picker. */
    function changeEffort(raw) {
      const value = raw || '';
      applyEffortPick(value);
      if (value) toast(t('llm.toast.effort', { value }), 'ok');
    }

    $('modelSelect').addEventListener('change', () => changeModel($('modelSelect').value));
    $('settingsModelSelect').addEventListener('change', () => changeModel($('settingsModelSelect').value));
    $('effortSelect').addEventListener('change', () => changeEffort($('effortSelect').value));
    $('settingsEffortSelect').addEventListener('change', () => changeEffort($('settingsEffortSelect').value));

    // Per-wrap ✕ buttons: click → reset the model or the effort to its empty default.
    document.querySelectorAll('.llm-pick-clear').forEach((btn) => {
      btn.addEventListener('click', () => {
        if (btn.dataset.clear === 'model') {
          applyModelPick('');
          toast(t('llm.toast.model_reset'), 'ok');
        } else if (btn.dataset.clear === 'effort') {
          applyEffortPick('');
          toast(t('llm.toast.effort_reset'), 'ok');
        }
      });
    });

    const resetLlmPicks = () => {
      applyModelPick('');
      applyEffortPick('');
      toast(t('llm.toast.reset_all'), 'ok');
    };
    $('llmResetAll').addEventListener('click', resetLlmPicks);
    $('settingsLlmReset').addEventListener('click', resetLlmPicks);
    // The missing-key hint: "仍然使用" keeps the pick (the user may configure the key
    // and restart), "换回后端默认模型" runs the same reset as the picker's ✕ button.
    (function bindApiKeyHint() {
      const dialog = $('apiKeyDialog');
      if (!dialog) return;
      const dismiss = () => {
        if (typeof dialog.close === 'function') dialog.close();
        else dialog.removeAttribute('open');
      };
      $('apiKeyKeep').addEventListener('click', dismiss);
      $('apiKeyReset').addEventListener('click', () => {
        const clearBtn = document.querySelector('.llm-pick-clear[data-clear="model"]');
        if (clearBtn) clearBtn.click();
        dismiss();
      });
      dialog.addEventListener('click', (event) => {
        if (event.target === dialog) dismiss();
      });
    })();

    $('steps').addEventListener('scroll', () => {
      if (atBottom()) show($('jumpBtn'), false);
    });
    $('jumpBtn').addEventListener('click', () => scrollToBottom());

    $('copyResultBtn').addEventListener('click', async () => {
      const raw = $('rawJson').textContent;
      if (!raw) { toast(t('result.none'), 'warn'); return; }
      toast((await copyText(raw)) ? t('copy.json_done') : t('copy.failed'), 'ok');
    });
    $('copyTextBtn').addEventListener('click', async () => {
      const text = buildResultPlainText();
      if (!text) { toast(t('result.none'), 'warn'); return; }
      toast((await copyText(text)) ? t('copy.text_done') : t('copy.failed'), 'ok');
    });
    const retryLastTaskBtn = $('retryLastTaskBtn');
    if (retryLastTaskBtn) retryLastTaskBtn.addEventListener('click', () => {
      if (state.running) { toast(t('session.busy_wait'), 'warn'); return; }
      const last = state.lastTaskText;
      if (!last) { toast(t('retry.no_text'), 'warn'); return; }
      toast(t('retry.toast', { text: shorten(last, 40) }), 'ok');
      startTask(last);
    });
    $('downloadMdBtn').addEventListener('click', () => {
      const md = buildResultMarkdown();
      if (!md) { toast(t('result.none'), 'warn'); return; }
      // Named after the task's title when the model gave one; the id keeps it unique.
      const fname = 'browser4-' + (fileSafeTitle() || 'result-' + (state.taskId || 'result').slice(-8)) + '.md';
      downloadBlob(md, fname, 'text/markdown;charset=utf-8');
      toast(t('download.done', { name: fname }), 'ok');
    });

    // ---- sidebar: workspace -> session tree ----
    $('sidebarToggle').addEventListener('click', () => setSidebarCollapsed(false));
    $('sidebarCollapse').addEventListener('click', () => setSidebarCollapsed(true));
    $('sidebarRefresh').addEventListener('click', () => { void loadSessions(true); });
    $('sidebarNewSession').addEventListener('click', () => { void startNewSession(); });

    // ---- task workspace picker (in the composer) ----
    const wsSelect = $('workspaceSelect');
    wsSelect.addEventListener('change', () => {
      const v = wsSelect.value;
      if (v === '__browse__') {
        // Picking a folder needs an absolute path, which only the backend can list.
        wsSelect.value = state.workspace || '';
        openFolderPicker(state.workspace || '');
        return;
      }
      setWorkspace(v);
      renderWorkspaceOptions();
      toast(state.workspace ? t('workspace.toast.set', { path: state.workspace }) : t('workspace.toast.temp'), 'ok');
    });
    $('refreshWorkspacesBtn').addEventListener('click', () => {
      void loadSessions(true);
      renderWorkspaceOptions();
    });

    // The session, the backend address and a task id to reopen are not settings: the
    // sidebar switches sessions, a served page talks to its own origin (`?backend=`
    // overrides it) and `?task=` opens a run started elsewhere.

    $('retryBackendBtn').addEventListener('click', async () => {
      const up = await probeBackend();
      toast(up ? t('backend.connected') : t('backend.toast.still_down'), up ? 'ok' : 'err');
    });
    $('closeBannerBtn').addEventListener('click', () => show($('backendBanner'), false));

    const dialog = $('settingsDialog');
    const openSettings = () => {
      if (!dialog) return;
      if (typeof dialog.showModal === 'function') dialog.showModal();
      else dialog.setAttribute('open', '');
    };
    const closeSettings = () => {
      if (!dialog) return;
      if (typeof dialog.close === 'function') dialog.close();
      else dialog.removeAttribute('open');
    };
    $('openSettingsBtn').addEventListener('click', openSettings);
    $('closeSettingsBtn').addEventListener('click', closeSettings);
    if (dialog && dialog.addEventListener) {
      dialog.addEventListener('click', (event) => {
        if (event.target === dialog) closeSettings();
      });
    }

    // --- browsers dialog ---
    const browsersDialog = $('browsersDialog');
    const openBrowsers = async () => {
      if (!browsersDialog) return;
      renderBrowsersDialog();
      if (typeof browsersDialog.showModal === 'function') browsersDialog.showModal();
      else browsersDialog.setAttribute('open', '');
    };
    const closeBrowsers = () => {
      if (!browsersDialog) return;
      if (typeof browsersDialog.close === 'function') browsersDialog.close();
      else browsersDialog.removeAttribute('open');
    };
    $('openBrowsersBtn').addEventListener('click', openBrowsers);
    $('closeBrowsersBtn').addEventListener('click', closeBrowsers);
    if (browsersDialog && browsersDialog.addEventListener) {
      browsersDialog.addEventListener('click', (event) => {
        if (event.target === browsersDialog) closeBrowsers();
      });
    }

    // --- floating dock (right-side vertical button column, active when composer minimized) ---
    // Mirror the first pass of the auto-scrolling track into the floating panel (skip the duplicated second pass).
    function populateFdExamples() {
      const track = document.querySelector('#examples .examples-track');
      const target = $('fdExamplesList');
      if (!track || !target) return;
      target.innerHTML = '';
      const chips = Array.from(track.querySelectorAll('.ex'));
      const half = chips.length / 2;
      chips.slice(0, half).forEach((chip) => {
        const clone = chip.cloneNode(true);
        clone.addEventListener('click', () => {
          $('taskInput').value = chip.dataset.task || '';
          autoGrow();
          // Expand the composer so the user sees what they picked right away.
          if (state.composerMinimized) setComposerMinimized(false);
          $('taskInput').focus();
        });
        target.appendChild(clone);
      });
      // Last row: open the full case library (showcase page) in a new window.
      const more = document.createElement('a');
      more.className = 'ex';
      more.href = './showcase.html';
      more.target = '_blank';
      more.rel = 'noopener';
      more.dataset.i18n = 'fd.examples.more';
      more.textContent = t('fd.examples.more');
      target.appendChild(more);
    }
    populateFdExamples();

    $('fdExpandComposer')?.addEventListener('click', () => {
      setComposerMinimized(false);
      $('taskInput')?.focus();
    });
    $('fdBrowsers')?.addEventListener('click', openBrowsers);
    $('fdSettings')?.addEventListener('click', openSettings);
    const fdExamplesPanel = $('fdExamplesPanel');
    const fdExamplesBtn = $('fdExamples');
    const fdExamplesClose = $('fdExamplesClose');
    if (fdExamplesBtn && fdExamplesPanel) {
      fdExamplesBtn.addEventListener('click', () => {
        const closed = fdExamplesPanel.classList.toggle('hidden');
        fdExamplesBtn.classList.toggle('active', !closed);
      });
    }
    fdExamplesClose?.addEventListener('click', () => {
      fdExamplesPanel?.classList.add('hidden');
      fdExamplesBtn?.classList.remove('active');
    });
    // ESC closes the fd examples panel too.
    document.addEventListener('keydown', (event) => {
      if (event.key === 'Escape' && !fdExamplesPanel?.classList.contains('hidden')) {
        fdExamplesPanel.classList.add('hidden');
        fdExamplesBtn?.classList.remove('active');
      }
    });
    // Click outside the panel to close it.
    document.addEventListener('click', (event) => {
      if (!fdExamplesPanel || fdExamplesPanel.classList.contains('hidden')) return;
      if (fdExamplesPanel.contains(event.target)) return;
      if (fdExamplesBtn && fdExamplesBtn.contains(event.target)) return;
      fdExamplesPanel.classList.add('hidden');
      fdExamplesBtn.classList.remove('active');
    });

    $('themeSelect').addEventListener('change', (event) => {
      applyThemeChoice(event.target.value);
      toast(event.target.value === 'light' ? t('ui.theme.light') :
        event.target.value === 'dark' ? t('ui.theme.dark') : t('ui.theme.auto'), 'ok');
    });

    // Language toggle
    $('langToggle')?.addEventListener('click', () => {
      const next = currentLang() === 'zh' ? 'en' : 'zh';
      setLanguage(next);
      updateLangToggle();
    });

    document.addEventListener('keydown', (event) => {
      if (event.key === 'Escape') {
        document.activeElement && document.activeElement.blur && document.activeElement.blur();
      }
    });
  }

  function updateLangToggle() {
    const btn = $('langToggle');
    if (!btn) return;
    btn.textContent = currentLang() === 'zh' ? '中文 / EN' : 'EN / 中文';
  }

  async function init() {
    const { taskParam, promptParam, freshSession } = readInitialState();
    // The resolved session/backend are now in `state`: paint the parts of the shell that
    // name them.
    syncComposerSession();
    $('taskInput').placeholder = t('task.placeholder');
    applyBackendLinks();
    // Apply language before anything renders its UI state
    applyLanguage();
    updateLangToggle();
    initSidebar();
    // Default: the run panel lives as a slim title bar so the result owns the main area.
    setRunMinimal(state.runMinimal);
    // If the user previously shrank the floating composer dock, restore that preference.
    state.composerMinimized = readStore(STORE_COMPOSER_MIN) === '1';
    setComposerMinimized(state.composerMinimal);
    bindEvents();
    // The head bootstrap already painted one palette; this only syncs the dialog's choice and
    // follows later OS switches while the choice is "auto".
    applyThemeChoice(themeChoice());
    if (window.matchMedia) {
      const preference = window.matchMedia('(prefers-color-scheme: dark)');
      const follow = () => { if (themeChoice() === 'auto') applyThemeChoice('auto'); };
      if (preference.addEventListener) preference.addEventListener('change', follow);
      else if (preference.addListener) preference.addListener(follow);
    }
    bindFolderPicker();
    bindFilePreview();
    renderWorkspaceOptions();
    resetRunUi();
    // Restore the empty state's text after resetRunUi rebuilt it.
    setLiveNote(t('run.live_note.no_task'));
    observeComposer();
    restoreComposerDraft();
    if (promptParam) {
      // A prompt handed over from the showcase page wins over the restored draft.
      $('taskInput').value = promptParam;
      saveComposerDraft();
      syncSubmitButton();
      $('taskInput').focus();
    }
    autoGrow();
    probeBackend(true);
    void loadSessions(true);
    // A page opened on a session that already has context restores it, so a refresh (or a
    // console link handed over from `-i`) does not look like a brand-new conversation. A
    // freshly generated session has nothing to restore and must keep the workspace picker.
    if (!taskParam) {
      if (freshSession) setSessionNew(true);
      else void loadSessionContext(state.session);
    }
    // The tree is cheap to read and worth keeping current: a task started from another
    // terminal shows up here without a reload. Hidden tabs skip it (no wasted requests).
    setInterval(() => { if (!document.hidden) void loadSessions(false); }, SIDEBAR_REFRESH_MS);
    if (taskParam) {
      loadExistingTask(taskParam);
    }
    startTicker();
  }

  init();
};

if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', boot);
else boot();
