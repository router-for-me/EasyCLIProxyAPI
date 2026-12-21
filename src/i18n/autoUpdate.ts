import { unpackLocaleTable, type LocaleTableEntry } from './table';

const messages = {
  "autoUpdate.title": ["自动更新", "Automatic updates", "自動更新", "Автоматические обновления", "Atualizações automáticas"],
  "autoUpdate.enabled": ["启用自动更新", "Enable automatic updates", "自動更新を有効にする", "Включить автоматические обновления", "Ativar atualizações automáticas"],
  "autoUpdate.hint": ["开启后，新版本将在后台自动下载，并在下次启动时安装。", "When on, new versions download in the background and install on the next launch.", "有効にすると、新しいバージョンをバックグラウンドでダウンロードし、次回起動時にインストールします。", "Когда включено, новые версии загружаются в фоне и устанавливаются при следующем запуске.", "Quando ativadas, as novas versões são baixadas em segundo plano e instaladas na próxima inicialização."],
  "autoUpdate.hintWebui": ["后台下载所选更新。macOS 上应用更新会自动重启 WebUI 并保留正在运行的内核。其他更新在下次启动时安装。", "Selected updates download in the background. On macOS, app updates restart the WebUI automatically and keep the core running. Other updates install on the next launch.", "選択した更新をバックグラウンドでダウンロードします。macOS ではアプリの更新時にコアを実行したまま WebUI を自動再起動します。その他の更新は次回起動時に適用します。", "Выбранные обновления загружаются в фоне. В macOS обновление приложения автоматически перезапускает WebUI без остановки ядра. Остальные обновления устанавливаются при следующем запуске.", "As atualizações selecionadas são baixadas em segundo plano. No macOS, a atualização do aplicativo reinicia a WebUI automaticamente e mantém o núcleo em execução. As demais são instaladas na próxima inicialização."],
  "autoUpdate.settings": ["更新对象与条件", "Update targets and conditions", "更新対象と条件", "Цели и условия обновления", "Itens e condições de atualização"],
  "autoUpdate.targets": ["更新对象", "Update", "更新対象", "Обновлять", "Atualizar"],
  "autoUpdate.app": ["应用", "Application", "アプリ", "Приложение", "Aplicativo"],
  "autoUpdate.core": ["内核", "Core", "コア", "Ядро", "Núcleo"],
  "autoUpdate.unsaved": ["未保存", "Unsaved changes", "未保存の変更", "Изменения не сохранены", "Alterações não salvas"],
  "autoUpdate.retry": ["清除失败记录并重试", "Clear failures and retry", "失敗履歴を消去して再試行", "Сбросить ошибки и повторить", "Limpar falhas e tentar novamente"],
  "autoUpdate.selectTarget": ["请至少选择应用或内核。", "Select the application or core.", "アプリまたはコアを選択してください。", "Выберите приложение или ядро.", "Selecione o aplicativo ou o núcleo."],
  "autoUpdate.phase.disabled": ["自动更新已关闭", "Automatic updates are off", "自動更新は無効です", "Автоматические обновления отключены", "As atualizações automáticas estão desativadas"],
  "autoUpdate.phase.downloading": ["正在下载和校验更新包", "Downloading and verifying the update", "更新をダウンロード・検証中", "Загрузка и проверка обновления", "Baixando e verificando a atualização"],
  "autoUpdate.phase.installing": ["正在安装更新", "Installing the update", "更新をインストール中", "Установка обновления", "Instalando a atualização"],
  "autoUpdate.phase.waiting-startup": ["更新已下载，等待下次启动", "Update downloaded; waiting for the next startup", "ダウンロード済み、次回起動を待機中", "Обновление загружено; ожидание следующего запуска", "Atualização baixada; aguardando a próxima inicialização"],
  "autoUpdate.phase.waiting-update": ["等待新版本", "Waiting for a newer version", "新しいバージョンを待機中", "Ожидание новой версии", "Aguardando uma versão mais recente"],
  "autoUpdate.phase.failed": ["更新失败", "Update failed", "更新に失敗しました", "Ошибка обновления", "Falha na atualização"],
  "autoUpdate.phase.completed": ["更新完成", "Update completed", "更新完了", "Обновление завершено", "Atualização concluída"],
} as const satisfies Record<string, LocaleTableEntry>;

const unpacked = unpackLocaleTable(messages);
export const autoUpdateZhCN = unpacked.zhCN;
export const autoUpdateEn = unpacked.en;
export const autoUpdateJa = unpacked.ja;
export const autoUpdateRu = unpacked.ru;
export const autoUpdatePtBR = unpacked.ptBR;
