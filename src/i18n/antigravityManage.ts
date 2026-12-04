import { getCurrentLocale, type AppLocale } from './index';
import { createTraditionalMessages } from './traditional';

const messages = {
  title: ['Antigravity管理', 'Antigravity Manager', 'Antigravity 管理'],
  description: [
    '通过运行目录下的独立 Antigravity CPA 副本接入本地 CPA API 与 OpenAI 兼容模型，不修改原版安装，也不在其他目录写入数据。',
    'Connect local CPA API and OpenAI-compatible models via a self-contained Antigravity CPA copy stored inside the runtime directory, without touching the original installation.',
    '実行ディレクトリ内の独立した Antigravity CPA コピー経由で CPA API や OpenAI 互換モデルを接続します。元の環境や外部フォルダには書き込みません。',
  ],
  tabModels: ['模型管理', 'Models', 'モデル管理'],
  tabCopy: ['副本设置', 'Copy Settings', 'コピー設定'],
  tabDiagnostics: ['运行诊断', 'Diagnostics', '診断'],
  refresh: ['刷新', 'Refresh', '更新'],
  openDataDir: ['打开运行数据目录', 'Open Data Folder', 'データフォルダを開く'],
  syncHistoryButton: ['同步会话', 'Sync History', '会話を同期'],
  syncHistoryActiveButton: ['会话已同步', 'History Synced', '会話同期中'],
  syncHistoryDialogTitle: ['与原版 Antigravity 同步会话数据', 'Sync Conversation History with Original App', '元の Antigravity と会話データを同期'],
  syncHistoryStatusSynced: ['当前状态：与原版同步', 'Current: Synced with Original', '現在: 元のアプリと同期中'],
  syncHistoryStatusSeparate: ['当前状态：独立保存（默认）', 'Current: Separate (Default)', '現在: 独立保存（既定）'],
  syncHistoryDesc: [
    '开启后，副本会将 conversations、brain、annotations、chapter_titles 与 presence 五个目录链接到原版 ~/.gemini/antigravity/，两边共享同一份对话记录。',
    'Links conversations, brain, annotations, chapter_titles, and presence to ~/.gemini/antigravity/ so both apps share the same conversations.',
    '有効にすると conversations・brain・annotations・chapter_titles・presence を ~/.gemini/antigravity/ にリンクし、会話履歴を共有します。',
  ],
  syncHistoryBackupNote: [
    '副本原有的本地会话会安全备份为 *.ecpa-local（不与原版强行合并），随时切回「独立保存」即可恢复；账号登录与凭据始终保持隔离。',
    'Existing copy-local history is safely backed up as *.ecpa-local and restored if you switch back to separate mode. Credentials remain isolated.',
    'コピー側の既存履歴は *.ecpa-local にバックアップされ、独立モードに戻すと復元されます。認証情報は常に分離されます。',
  ],
  syncHistoryConcurrentWarning: [
    '开启同步时请勿同时运行原版 Antigravity 与 Antigravity CPA，否则可能导致对话列表互相覆盖。',
    'Do not run original Antigravity and Antigravity CPA at the same time while synced, or conversation lists may overwrite each other.',
    '同期中は元の Antigravity と Antigravity CPA を同時に起動しないでください。',
  ],
  syncHistoryOriginalRunningWarning: [
    '检测到原版 Antigravity 当前正在运行，建议先退出原版再启动 Antigravity CPA。',
    'Original Antigravity is currently running. Close it before launching Antigravity CPA.',
    '元の Antigravity が実行中です。Antigravity CPA を起動する前に終了することをおすすめします。',
  ],
  syncHistoryRestartHint: [
    'Antigravity CPA 当前正在运行，切换后需重启 Antigravity CPA 生效。',
    'Antigravity CPA is currently running; restart it for the change to take effect.',
    'Antigravity CPA が実行中のため、再起動後に反映されます。',
  ],
  syncHistoryEnableAction: ['开启与原版同步', 'Enable Sync', '同期を有効にする'],
  syncHistoryDisableAction: ['切回独立保存', 'Switch to Separate', '独立保存に戻す'],
  syncHistoryEnabledNotice: ['已开启与原版会话同步。', 'Conversation history sync enabled.', '会話データの同期を有効にしました。'],
  syncHistoryDisabledNotice: ['已切回独立会话保存。', 'Switched back to separate conversation history.', '会話データの独立保存に戻しました。'],
  syncHistoryRestartNotice: ['会话同步设置已保存，重启 Antigravity CPA 后生效。', 'History sync setting saved. Restart Antigravity CPA to apply.', '同期設定を保存しました。Antigravity CPA の再起動後に反映されます。'],
  mergeHistoryTitle: ['将副本历史会话合并到原版', 'Merge Copy Conversations into Original', 'コピーの会話を元のアプリに統合'],
  mergeHistoryEmpty: ['当前副本中没有可合并的本地会话。', 'No copy-local conversations found to merge.', '統合できるコピー側のローカル会話はありません。'],
  mergeHistoryAllMerged: ['副本中的 {total} 条本地会话已全部存在于原版中。', 'All {total} copy-local conversations already exist in the original app.', 'コピー側の {total} 件の会話はすべて元のアプリに存在します。'],
  mergeHistorySummary: ['检测到 {total} 条副本本地会话，其中 {mergeable} 条尚未合并到原版。', 'Found {total} copy-local conversations ({mergeable} not yet in the original app).', 'コピー側に {total} 件のローカル会話が見つかりました（うち {mergeable} 件が未統合）。'],
  mergeHistoryFromBackupNote: ['（读取自开启同步时保留的 *.ecpa-local 备份目录）', '(Reading from the *.ecpa-local backup kept when sync was enabled)', '（同期有効化時に退避された *.ecpa-local から読み込み）'],
  mergeHistorySafetyNote: ['按会话 ID 只复制不覆盖，且保留副本原文件不删除；合并前请先关闭原版 Antigravity 与 Antigravity CPA。', 'Copies by conversation ID without overwriting original data or deleting copy files. Close both original Antigravity and Antigravity CPA first.', '会話 ID 単位で上書きせずコピーします（元のコピー側ファイルも保持）。実行前に両方とも終了してください。'],
  mergeHistoryCloseAppsFirst: ['检测到原版或 CPA 副本正在运行，请先全部关闭后再执行合并。', 'Close both original Antigravity and Antigravity CPA before merging.', '元の Antigravity と Antigravity CPA の両方を終了してから統合してください。'],
  mergeHistoryAction: ['合并到原版 ({count})', 'Merge into Original ({count})', '元のアプリに統合 ({count})'],
  mergeHistoryActionEmpty: ['暂无新增可合并', 'Nothing New to Merge', '新規統合対象なし'],
  mergingHistory: ['正在合并会话…', 'Merging...', '統合中…'],
  mergeHistoryDoneNotice: ['已合并 {merged} 条会话到原版（跳过已存在 {skipped} 条），重新打开 Antigravity 即可看到。', 'Merged {merged} conversation(s) into original Antigravity ({skipped} already existed). Reopen Antigravity to view them.', '{merged} 件の会話を元のアプリに統合しました（既存 {skipped} 件をスキップ）。'],
  mergeHistoryNoneNotice: ['没有需要新增合并的会话（已存在 {skipped} 条）。', 'No new conversations to merge ({skipped} already existed).', '新しく統合する会話はありませんでした（既存 {skipped} 件）。'],
  launchCopy: ['启动 Antigravity CPA', 'Launch Antigravity CPA', 'Antigravity CPA を起動'],
  oneClickBuild: ['一键构建副本', 'Build Isolated Copy', 'コピーを一括ビルド'],
  copyRunning: ['CPA 副本运行中', 'CPA Copy Running', 'CPA コピー実行中'],
  copyNotBuilt: ['尚未构建副本', 'Copy Not Built', 'コピー未構築'],
  copyReady: ['副本已就绪 v{version}', 'Copy Ready v{version}', 'コピー準備完了 v{version}'],
  loading: ['正在加载 Antigravity 管理状态…', 'Loading Antigravity management status...', 'Antigravity 管理状態を読み込み中…'],

  // Onboarding strip (shown when copy is not built yet)
  setupReadyTitle: ['尚未构建 Antigravity CPA 隔离副本', 'Isolated Antigravity CPA Copy Not Built Yet', 'Antigravity CPA 分離コピーが未構築です'],
  setupReadyDesc: [
    '点击右侧「一键构建副本」将自动准备 Electron {version} 运行时并在运行目录下生成隔离副本，完成后即可直接使用下方接入的模型。',
    'Click "Build Isolated Copy" to automatically prepare Electron {version} and build the isolated copy inside the runtime directory.',
    '「コピーを一括ビルド」をクリックすると Electron {version} を自動準備し、実行ディレクトリ内に分離コピーを構築します。',
  ],
  setupNeedSourceTitle: ['需要先指定原版 Antigravity 安装目录', 'Select Official Antigravity Folder First', '公式 Antigravity フォルダを指定してください'],
  setupSourceIncompatibleTitle: ['检测到 Antigravity，但无法构建副本', 'Antigravity found, but this installation cannot be used to build the copy', 'Antigravity は検出されましたが、このインストールからコピーを作成できません'],
  setupSourceIncompatibleDesc: ['检测到 v{version}。可用于构建的版本：{versions}。请查看诊断。', 'Detected v{version}. Supported versions for building the copy are {versions}. See Diagnostics for details.', 'v{version} を検出しました。コピーの作成に対応するバージョンは {versions} です。診断で詳細を確認してください。'],
  setupNeedSourceDesc: [
    '未在默认位置检测到受支持的原版 Antigravity（支持版本：{versions}），请先选择安装目录后再一键构建。',
    'No supported official Antigravity installation was detected (supported: {versions}). Choose the folder first to build.',
    '対応する公式 Antigravity が見つかりませんでした（対応: {versions}）。インストール先を指定してください。',
  ],
  setupPickSource: ['选择原版目录…', 'Select Source Folder...', 'インストール先を選択…'],
  setupCheckSourceOk: ['原版 v{version} 已校验', 'Official v{version} verified', '公式 v{version} 検証済み'],
  setupCheckElectronReady: ['运行时已缓存', 'Runtime cached', 'ランタイム準備済み'],
  setupCheckElectronAuto: ['构建时自动下载运行时', 'Runtime auto-downloads on build', 'ビルド時に自動ダウンロード'],
  setupCheckStorage: ['全部数据存于运行目录', 'Stored in runtime directory', '実行ディレクトリ内に保存'],

  // Models tab & Add Models modal
  addModelsButton: ['添加模型', 'Add Models', 'モデルを追加'],
  addModelsDialogTitle: ['添加接入模型', 'Add Models', '接続モデルを追加'],
  addModelsDialogSubtitle: [
    '从本地 CPA API 或自定义 OpenAI 兼容服务拉取并勾选模型，也可在底部直接输入模型 ID 添加。',
    'Fetch and select models from local CPA API or a custom OpenAI-compatible endpoint, or enter a model ID directly below.',
    'ローカル CPA API またはカスタム OpenAI 互換サービスからモデルを取得・選択するか、下部で直接モデル ID を入力してください。',
  ],
  sourceCardTitle: ['模型来源与获取', 'Model Source & Discovery', 'モデルソースと取得'],
  sourceCpa: ['本地 CPA API', 'Local CPA API', 'ローカル CPA API'],
  sourceCustom: ['自定义 OpenAI 兼容服务', 'Custom OpenAI-Compatible', 'カスタム OpenAI 互換'],
  cpaEndpointLabel: ['CPA 接口地址', 'CPA Endpoint', 'CPA エンドポイント'],
  cpaKeyLabel: ['使用 CPA 密钥', 'CPA API Key', 'CPA API キー'],
  customBaseUrlLabel: ['接口根地址', 'Base URL', 'ベース URL'],
  customBaseUrlPlaceholder: ['例如 http://127.0.0.1:8317/v1 或 https://api.openai.com/v1', 'e.g. http://127.0.0.1:8317/v1 or https://api.openai.com/v1', '例: http://127.0.0.1:8317/v1'],
  customApiKeyLabel: ['API Key', 'API Key', 'API キー'],
  customApiKeyPlaceholder: ['本机服务可留空', 'Optional for local servers', 'ローカルサービスは空欄可'],
  fetchModels: ['获取模型列表', 'Fetch Models', 'モデル一覧を取得'],
  refreshModels: ['刷新列表', 'Refresh List', '一覧を更新'],
  fetchingModels: ['正在获取模型…', 'Fetching models...', 'モデルを取得中…'],
  searchModelsPlaceholder: ['搜索模型 ID…', 'Filter models by ID...', 'モデル ID で検索…'],
  selectAll: ['全选', 'Select all', 'すべて選択'],
  clearSelection: ['清空选择', 'Clear', '選択解除'],
  selectedCount: ['已选 {selected} / {total}', '{selected} / {total} selected', '{selected} / {total} 選択中'],
  alreadyAdded: ['已接入', 'Added', '接続済み'],
  noMatchingModels: ['未找到匹配的模型。', 'No models match your filter.', '一致するモデルがありません。'],
  addSelectedModels: ['添加所选模型', 'Add Selected Models', '選択したモデルを追加'],
  addSelectedModelsCount: ['添加所选模型 ({count})', 'Add Selected ({count})', '選択を追加 ({count})'],
  addingModels: ['正在添加…', 'Adding...', '追加中…'],
  manualAddLabel: ['手动添加模型 ID', 'Or enter a model ID directly', 'モデル ID を直接入力'],
  manualModelPlaceholder: ['输入模型 ID，如 claude-opus-4-6 或 gpt-5.4', 'Enter model ID, e.g. claude-opus-4-6 or gpt-5.4', 'モデル ID を入力 (例: claude-opus-4-6)'],
  manualAddButton: ['添加', 'Add', '追加'],
  noDiscoveredModels: ['该端点未返回可用模型。', 'No models were returned by this endpoint.', '利用可能なモデルが見つかりませんでした。'],
  customFetchPrompt: ['填写接口根地址后，点击「获取模型列表」拉取可用模型。', 'Enter a Base URL above and click "Fetch Models" to load available models.', 'ベース URL を入力し「モデル一覧を取得」をクリックしてください。'],

  savedModelsTitle: ['已接入的模型', 'Connected Models', '接続済みモデル'],
  savedModelsRestartHint: [
    '新增、移除模型或修改上下文窗口后，请重启 Antigravity CPA（或在托盘菜单点「重新加载 CPA 模型目录」）以刷新原生模型列表。',
    'After adding/removing models or changing context window, restart Antigravity CPA (or reload the model catalogue from its menu) to refresh the native model list.',
    'モデルの追加・削除やコンテキスト長の変更後は、Antigravity CPA を再起動してモデル一覧を更新してください。',
  ],
  contextRangeError: [
    '上下文窗口需在 8K 到 10000K 之间。',
    'Context window must be between 8K and 10000K.',
    'コンテキスト長は 8K〜10000K の範囲で指定してください。',
  ],
  dismissTestResult: ['关闭测试结果', 'Dismiss test result', 'テスト結果を閉じる'],
  noSavedModels: ['尚未接入任何 CPA / 外部模型', 'No CPA or external models connected yet', 'CPA / 外部モデルはまだ接続されていません'],
  noSavedModelsHint: [
    '点击下方按钮从本地 CPA API 或自定义服务选择模型，添加到 Antigravity 原生选择器与 Orchestrator。',
    'Click the button below to pick models from local CPA API or a custom endpoint and inject them into Antigravity.',
    '下のボタンからローカル CPA API や外部サービスのモデルを選択し、Antigravity に追加してください。',
  ],
  badgeCpa: ['CPA', 'CPA', 'CPA'],
  badgeCustom: ['自定义', 'Custom', 'カスタム'],
  contextLabel: ['上下文 (K)', 'Context (K)', 'コンテキスト (K)'],
  wireModeLabel: ['协议', 'Wire API', 'プロトコル'],
  wireAuto: ['自动', 'Auto', '自動'],
  wireChat: ['Chat Completions', 'Chat Completions', 'Chat Completions'],
  wireResponses: ['Responses API', 'Responses API', 'Responses API'],
  imagesToggle: ['支持图片', 'Images', '画像対応'],
  effortsLabel: ['推理档位', 'Reasoning Efforts', '推論レベル'],
  effortsAutoHint: ['自动推导：{efforts}', 'Auto: {efforts}', '自動: {efforts}'],
  effortsNone: ['无档位（单模型）', 'Single model (no tiers)', '単一モデル'],
  testChat: ['测试对话', 'Test Chat', 'チャットテスト'],
  testTools: ['测试工具', 'Test Tools', 'ツールテスト'],
  testing: ['测试中…', 'Testing...', 'テスト中…'],
  remove: ['移除', 'Remove', '削除'],
  editModel: ['配置', 'Configure', '設定'],
  saveChanges: ['保存', 'Save', '保存'],
  cancel: ['取消', 'Cancel', 'キャンセル'],
  close: ['关闭', 'Close', '閉じる'],
  displayNameLabel: ['显示名称（可选）', 'Display Name (optional)', '表示名 (任意)'],
  displayNamePlaceholder: ['留空则默认使用模型 ID', 'Leave blank to use model ID', '空欄の場合はモデル ID を使用'],
  testPassed: ['测试通过（{ms} ms · {wire}）：{msg}', 'Passed ({ms} ms · {wire}): {msg}', '成功 ({ms} ms · {wire}): {msg}'],
  testFailed: ['测试未通过（{ms} ms · {wire}）：{msg}', 'Failed ({ms} ms · {wire}): {msg}', '失敗 ({ms} ms · {wire}): {msg}'],

  // Copy Settings tab
  isolationBannerTitle: ['完全隔离，数据全部保存在当前运行目录', 'Fully Isolated — Everything Stored in Runtime Directory', '完全分離 — 全データを実行ディレクトリ内に保存'],
  isolationBannerDesc: [
    '构建过程仅以只读方式读取原版安装包，隔离副本程序、Electron 缓存、副本用户数据（profile/）与诊断日志全部存放在 EasyCLIProxyAPI 运行目录下的 antigravity-bridge/ 中；使用独立标识（com.ecpa.antigravity）、独立系统凭据槽位（ecpa-ag-001）与 ecpa-agy:// 回调协议，不污染系统 AppData，也不影响原版。',
    'Building reads the original installation read-only. The isolated copy, Electron cache, user profile (profile/), and diagnostics are all stored inside antigravity-bridge/ under EasyCLIProxyAPI\'s runtime directory with its own identity (com.ecpa.antigravity), credential slot (ecpa-ag-001), and ecpa-agy:// protocol — nothing is written to system AppData or the original installation.',
    'ビルドは元のインストールを読み取り専用で参照し、分離コピー・キャッシュ・ユーザーデータ・診断ログはすべて実行ディレクトリ配下の antigravity-bridge/ に保存されます。',
  ],
  storageCardTitle: ['隔离副本与运行目录存储', 'Isolated Copy & Runtime Storage', '分離コピーと実行ディレクトリ保存'],
  storageRootLabel: ['统一存储目录（运行目录内）', 'Unified Storage Directory (Runtime Dir)', '保存ルートディレクトリ'],
  storageCopyPathLabel: ['隔离副本位置', 'Copy Location', 'コピー保存先'],
  storageProfilePathLabel: ['副本用户数据（登录态/会话/日志）', 'Profile Data (Sessions / Logs)', 'プロファイルデータ'],
  openProfileDir: ['打开用户数据目录', 'Open Profile Folder', 'プロファイルを開く'],

  stepSourceTitle: ['原版 Antigravity 安装来源（只读）', 'Official Antigravity Source (Read-Only)', '公式 Antigravity ソース (読み取り専用)'],
  sourcePathLabel: ['原版目录路径', 'Source Installation Path', 'ソースインストールパス'],
  browse: ['浏览…', 'Browse...', '参照…'],
  sourceStatusVerified: ['已验证官方版本 v{version}（SHA-256 匹配）', 'Verified official v{version} (SHA-256 matched)', '公式 v{version} 検証済み (SHA-256 一致)'],
  sourceStatusFoundUnverified: ['检测到 v{version}（{msg}）', 'Detected v{version} ({msg})', 'v{version} 検出 ({msg})'],
  sourceStatusMissing: ['未找到原版 Antigravity（支持版本：{versions}）', 'Original Antigravity not found (supported: {versions})', '公式 Antigravity が見つかりません (対応: {versions})'],

  advancedCardTitle: ['副本选项与运行时缓存', 'Copy Options & Runtime Cache', 'コピー設定とランタイムキャッシュ'],
  electronDesc: [
    '一键构建时会自动下载并校验官方 Electron {version} 宿主包（缓存于运行目录 cache/）；如处于离线环境，也可以手动选择本地 ZIP 包。',
    'One-click build automatically downloads and SHA-256 verifies Electron {version} into runtime cache/; for offline environments you can pick a local ZIP below.',
    '一括ビルド時に公式 Electron {version} を自動ダウンロード・検証します。オフライン環境ではローカル ZIP も指定できます。',
  ],
  electronVerified: ['已缓存并校验通过：{name}（{size} MB）', 'Cached & verified: {name} ({size} MB)', 'キャッシュ・検証済み: {name} ({size} MB)'],
  electronMissing: ['尚未缓存 {name}（点击构建时将自动下载）', '{name} not cached (auto-downloads on build)', '{name} 未キャッシュ（ビルド時に自動取得）'],
  downloadElectron: ['提前下载 Electron {version}', 'Pre-download Electron {version}', 'Electron {version} を事前取得'],
  downloadingElectron: ['正在下载并校验 Electron…', 'Downloading & verifying Electron...', 'Electron をダウンロード中…'],
  pickLocalArchive: ['选择本地 ZIP…', 'Pick Local ZIP...', 'ローカル ZIP を選択…'],

  shareGeminiLabel: ['共享原版全局规则与 Skills（GEMINI.md、skills/）', 'Share global rules & Skills with original app (GEMINI.md, skills/)', '元のアプリとグローバルルール・Skills を共有'],
  shareGeminiHint: [
    '开启后，副本会将原版 ~/.gemini 下的全局规则与 Skills 链接到运行目录 profile/gemini 下，会话历史与账号凭据依然完全隔离。',
    'Links global rules and Skills from ~/.gemini into the runtime profile while keeping conversations and credentials strictly isolated.',
    '有効にすると ~/.gemini のルールと Skills のみをリンクし、会話履歴と認証情報は完全に分離します。',
  ],
  buildCopy: ['一键构建副本', 'Build Isolated Copy', 'コピーを一括ビルド'],
  rebuildCopy: ['重新构建副本', 'Rebuild Copy', 'コピーを再ビルド'],
  buildingCopy: ['正在准备运行时并构建副本…', 'Preparing runtime & building copy...', 'ランタイム準備・ビルド中…'],
  openCopyDir: ['打开副本目录', 'Open Copy Folder', 'コピーフォルダを開く'],
  removeCopy: ['删除副本', 'Delete Copy', 'コピーを削除'],
  confirmRemoveCopy: ['确认删除已构建的隔离副本？原版 Antigravity、模型配置及用户数据不会被删除。', 'Delete the built isolated copy? Original Antigravity, model connections, and profile data will be kept.', 'ビルド済みの分離コピーを削除しますか？元のアプリやモデル設定は保持されます。'],
  buildMetaVersion: ['已构建版本', 'Built Version', 'ビルドバージョン'],
  buildMetaTime: ['构建时间', 'Built At', 'ビルド日時'],
  buildMetaPatches: ['已应用补丁', 'Applied Patches', '適用済みパッチ'],
  patchLoginIsolated: ['凭据存储隔离', 'Credential Isolation', '認証情報の分離'],
  patchContextCap: ['256K 上下文上限解除', '256K Context Cap Lifted', '256K 上限解除'],
  patchRenderer: ['Orchestrator 角色解锁', 'Orchestrator Roles Unlocked', 'Orchestrator 対応'],
  platformUnsupported: [
    '当前平台暂不支持一键构建 Antigravity CPA 副本（仅支持 Windows x64 / macOS Apple Silicon），但仍可配置并测试 CPA 模型。',
    'One-click copy building is only supported on Windows x64 and macOS Apple Silicon; you can still manage and test CPA models here.',
    'このプラットフォームではワンクリックビルドは未対応ですが、CPA モデルの管理とテストは利用できます。',
  ],

  // Diagnostics tab
  cataloguePreviewTitle: ['注入模型目录预览（fetchAvailableModels）', 'Injected Model Catalogue Preview (fetchAvailableModels)', '注入モデルカタログプレビュー'],
  cataloguePreviewHint: [
    '下方展示 Antigravity 语言服务向本地桥接代理请求模型目录时，将追加到原生选择器与 Orchestrator 的模型条目。',
    'Shows the exact entries that the local cloud proxy injects into Antigravity native model picker and Orchestrator.',
    'ローカルクラウドプロキシが Antigravity に注入するモデルエントリのプレビューです。',
  ],
  colModelId: ['注入 ID', 'Injected ID', '注入 ID'],
  colDisplayName: ['选择器名称', 'Display Name', '表示名'],
  colSlot: ['占位枚举', 'Placeholder Slot', 'スロット'],
  colContext: ['上下文 / 最大输出', 'Context / Max Output', 'コンテキスト / 最大出力'],
  colCapabilities: ['能力', 'Capabilities', '機能'],
  noCatalogueEntries: ['暂无启用的模型连接，目录注入为空。', 'No enabled connections; nothing will be injected.', '有効な接続がありません。'],

  diagnosticsStatsTitle: ['云端桥接代理诊断', 'Cloud Proxy Diagnostics', 'クラウドプロキシ診断'],
  openDiagnosticsDir: ['打开诊断目录', 'Open Diagnostics Folder', '診断フォルダを開く'],
  statTotalRequests: ['代理总请求数', 'Total Proxied Requests', '総プロキシリクエスト'],
  statExternalRequests: ['外部/CPA 生成请求', 'External / CPA Calls', '外部 / CPA リクエスト'],
  statPromptTokens: ['累计输入 Token', 'Total Prompt Tokens', '累計入力トークン'],
  statCacheHitRate: ['提示缓存命中率', 'Prompt Cache Hit Rate', 'キャッシュヒット率'],
  recentCallsTitle: ['最近外部模型调用记录（不记录对话正文或密钥）', 'Recent External Calls (No Prompts or Keys Logged)', '最近の外部モデル呼び出し履歴'],
  noRecentCalls: ['暂无调用记录。启动 Antigravity CPA 并使用 CPA 模型后会在此显示结构统计。', 'No call records yet. Launch Antigravity CPA and use a CPA model to inspect traffic stats here.', '呼び出し履歴はまだありません。'],
  colTime: ['时间', 'Time', '時刻'],
  colModel: ['模型', 'Model', 'モデル'],
  colTurns: ['轮次', 'Turns', 'ターン'],
  colTokens: ['输入 / 缓存 Token', 'Prompt / Cached Tokens', '入力 / キャッシュ'],
} as const;

export type AntigravityManageMessageKey = keyof typeof messages;

const zhCNFlat = Object.fromEntries(
  Object.entries(messages).map(([k, v]) => [k, v[0]]),
) as Record<AntigravityManageMessageKey, string>;

const zhTWMessages = createTraditionalMessages(zhCNFlat);

export function agyManageText(
  key: AntigravityManageMessageKey,
  locale: AppLocale = getCurrentLocale(),
  vars?: Record<string, string | number>,
): string {
  let text: string;
  if (locale === 'zh-TW') {
    text = zhTWMessages[key] ?? messages[key][0];
  } else if (locale === 'ja') {
    text = messages[key][2] ?? messages[key][1] ?? messages[key][0];
  } else if (locale === 'zh-CN') {
    text = messages[key][0];
  } else {
    text = messages[key][1] ?? messages[key][0];
  }
  if (!vars) return text;
  return text.replace(/\{(\w+)\}/g, (_, name: string) =>
    vars[name] !== undefined ? String(vars[name]) : `{${name}}`,
  );
}
