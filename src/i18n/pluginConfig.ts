import { createBespokeI18n, type BespokeEntry } from './bespoke';

const messages = {
  title: ["插件配置", "Plugin configuration", "プラグイン設定", "Настройка плагина", "Configuração do plugin"],
  enabled: ["启用此插件", "Enable this plugin", "このプラグインを有効化", "Включить этот плагин", "Ativar este plugin"],
  enabledHint: ["还需要开启插件总开关，插件才能运行。", "The global plugin switch must also be enabled for this plugin to run.", "実行するにはプラグイン全体のスイッチも有効にしてください。", "Чтобы плагин работал, должен быть включен и общий переключатель плагинов.", "A opção global de plugins também precisa estar ativada para que este plugin funcione."],
  priority: ["优先级", "Priority", "優先度", "Приоритет", "Prioridade"],
  priorityHint: ["整数，默认值为 0。", "An integer; the default is 0.", "整数。既定値は 0 です。", "Целое число; по умолчанию 0.", "Use um número inteiro. O padrão é 0."],
  fields: ["插件参数", "Plugin parameters", "プラグインのパラメーター", "Параметры плагина", "Parâmetros do plugin"],
  fieldsHint: ["仅保存修改过的参数；清空文本框会移除此项配置并恢复插件默认值。", "Only edited parameters are saved. Clearing a text field removes its configuration and restores the plugin default.", "変更した項目だけを保存します。入力欄を空にすると設定を削除し、プラグインの既定値に戻します。", "Сохраняются только измененные параметры. Очистка поля удаляет его настройку и возвращает значение плагина по умолчанию.", "Somente os parâmetros editados serão salvos. Limpar um campo de texto remove sua configuração e restaura o padrão do plugin."],
  inherit: ["未设置 / 默认", "Unset / default", "未設定 / 既定", "Не задано / по умолчанию", "Não definido / padrão"],
  raw: ["自定义配置（JSON）", "Custom configuration (JSON)", "カスタム設定（JSON）", "Своя конфигурация (JSON)", "Configuração personalizada (JSON)"],
  rawHint: ["此插件未声明配置字段。可在这里编辑 JSON 对象；启用状态和优先级请使用上方控件。删除键会移除此项配置，null 会作为 JSON 值保存。", "This plugin declares no configuration fields. Edit a JSON object here; use the controls above for enabled and priority. Removing a key deletes its configuration; null is saved as a JSON value.", "設定項目が宣言されていないため、JSON オブジェクトを編集できます。有効状態と優先度は上の欄で設定してください。キーを削除すると設定を削除し、null は JSON 値として保存します。", "Плагин не объявляет полей конфигурации. Здесь можно редактировать JSON-объект; состояние и приоритет задаются элементами выше. Удаление ключа удаляет настройку, null сохраняется как значение JSON.", "Este plugin não declara campos de configuração. Edite um objeto JSON aqui; use os controles acima para a ativação e a prioridade. Remover uma chave exclui sua configuração; null é salvo como valor JSON."],
  invalid_priority: ["请输入有效的安全整数。", "Enter a valid safe integer.", "有効な安全整数を入力してください。", "Введите корректное безопасное целое число.", "Insira um número inteiro seguro."],
  invalid_integer: ["请输入有效的安全整数。", "Enter a valid safe integer.", "有効な安全整数を入力してください。", "Введите корректное безопасное целое число.", "Insira um número inteiro seguro."],
  invalid_number: ["请输入有限数值。", "Enter a finite number.", "有限の数値を入力してください。", "Введите конечное число.", "Insira um número finito."],
  invalid_enum: ["请选择插件声明的选项。", "Choose one of the options declared by the plugin.", "プラグインが宣言した選択肢を選んでください。", "Выберите один из вариантов, объявленных плагином.", "Selecione uma das opções declaradas pelo plugin."],
  invalid_json: ["JSON 格式无效。", "Invalid JSON.", "JSON の形式が無効です。", "Некорректный JSON.", "JSON inválido."],
  expected_array: ["请输入 JSON 数组。", "Enter a JSON array.", "JSON 配列を入力してください。", "Введите массив JSON.", "Insira um array JSON."],
  expected_object: ["请输入 JSON 对象。", "Enter a JSON object.", "JSON オブジェクトを入力してください。", "Введите объект JSON.", "Insira um objeto JSON."],
  reserved: ["请使用上方控件修改 enabled 和 priority。", "Use the controls above to edit enabled and priority.", "enabled と priority は上の欄で変更してください。", "Изменяйте enabled и priority элементами выше.", "Use os controles acima para editar a ativação e a prioridade."],
  invalid: ["请修正标注的配置项。", "Correct the highlighted configuration fields.", "表示された設定項目を修正してください。", "Исправьте отмеченные поля конфигурации.", "Corrija os campos de configuração destacados."],
  unsaved: ["有尚未保存的修改。", "There are unsaved changes.", "未保存の変更があります。", "Есть несохраненные изменения.", "Há alterações não salvas."],
  keepEditing: ["继续编辑", "Keep editing", "編集を続ける", "Продолжить редактирование", "Continuar editando"],
  discard: ["放弃修改", "Discard changes", "変更を破棄", "Отменить изменения", "Descartar alterações"],
  loadFailed: ["加载插件配置失败", "Could not load plugin configuration", "プラグイン設定を読み込めませんでした", "Не удалось загрузить настройки плагина", "Não foi possível carregar a configuração do plugin"],
  saveFailed: ["保存插件配置失败", "Could not save plugin configuration", "プラグイン設定を保存できませんでした", "Не удалось сохранить настройки плагина", "Não foi possível salvar a configuração do plugin"],
  retry: ["重试", "Retry", "再試行", "Повторить", "Tentar novamente"],
} as const satisfies Record<string, BespokeEntry>;

export type PluginConfigMessage = keyof typeof messages;
const { ptBR, text } = createBespokeI18n(messages);
export const pluginConfigPtBR = ptBR;
export const pluginConfigText = text;
