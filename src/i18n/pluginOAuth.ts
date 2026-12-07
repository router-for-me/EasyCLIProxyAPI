import { createBespokeI18n, type BespokeEntry } from './bespoke';

const messages = {
  title: ["插件登录", "Plugin sign-in", "プラグインのログイン", "Вход через плагин", "Login por plugin"],
  providerTitle: ["{name} OAuth", "{name} OAuth", "{name} OAuth", "{name} OAuth", "OAuth de {name}"],
  providerHint: ["通过插件登录并保存账号凭据。", "Sign in through this plugin and save account credentials.", "プラグインでログインし、アカウントの認証情報を保存します。", "Войдите через этот плагин и сохраните учетные данные аккаунта.", "Entre por este plugin para salvar as credenciais da conta."],
  loadFailed: ["无法加载插件登录入口，请刷新重试。", "Could not load plugin sign-in options. Refresh to retry.", "プラグインのログイン項目を読み込めませんでした。更新して再試行してください。", "Не удалось загрузить варианты входа плагина. Обновите страницу и повторите.", "Não foi possível carregar as opções de login do plugin. Atualize para tentar novamente."],
  starting: ["正在获取登录链接…", "Requesting a sign-in link…", "ログインリンクを取得中…", "Получение ссылки для входа…", "Solicitando link de login…"],
  waiting: ["等待完成授权…", "Waiting for authorization…", "認証の完了を待っています…", "Ожидание авторизации…", "Aguardando autorização…"],
  success: ["授权完成，凭据已保存。", "Authorization completed and credentials saved.", "認証が完了し、認証情報が保存されました。", "Авторизация завершена, учетные данные сохранены.", "Autorização concluída e credenciais salvas."],
  failed: ["授权失败，请重试。", "Authorization failed. Please retry.", "認証に失敗しました。再試行してください。", "Авторизация не удалась. Повторите.", "Não foi possível autorizar. Tente novamente."],
  expired: ["登录已过期，请重新获取链接。", "Sign-in expired. Request a new link.", "ログインの有効期限が切れました。新しいリンクを取得してください。", "Вход истек. Запросите новую ссылку.", "O login expirou. Solicite um novo link."],
  unavailable: ["此插件当前无法登录，请确认插件已启用。", "Sign-in is unavailable. Check that the plugin is enabled.", "現在ログインできません。プラグインが有効か確認してください。", "Вход недоступен. Убедитесь, что плагин включен.", "Login indisponível. Verifique se o plugin está ativado."],
  entry: ["登录入口", "Sign-in entry", "ログイン項目", "Вход", "Opção de login"],
  missingState: ["内核未返回登录会话，无法检查授权状态。", "The kernel returned no sign-in session to check.", "カーネルからログインセッションが返されなかったため、状態を確認できません。", "Ядро не вернуло сеанс входа, поэтому проверить статус нельзя.", "O núcleo não retornou uma sessão de login para verificar."],
  invalidUrl: ["登录链接无效。", "Invalid sign-in URL.", "ログイン URL が無効です。", "Некорректная ссылка для входа.", "URL de login inválida."],
  link: ["登录链接", "Sign-in URL", "ログイン URL", "Ссылка для входа", "URL de login"],
  open: ["在浏览器中打开", "Open in browser", "ブラウザーで開く", "Открыть в браузере", "Abrir no navegador"],
  copy: ["复制链接", "Copy link", "リンクをコピー", "Скопировать ссылку", "Copiar link"],
  refresh: ["重新生成链接", "Regenerate link", "リンクを再生成", "Создать новую ссылку", "Gerar novo link"],
  code: ["设备验证码", "Device code", "デバイスコード", "Код устройства", "Código do dispositivo"],
  copyCode: ["复制验证码", "Copy code", "コードをコピー", "Скопировать код", "Copiar código"],
  deviceHint: ["打开登录链接，并输入此验证码完成授权。", "Open the sign-in URL and enter this code to authorize.", "ログイン URL を開き、このコードを入力して認証してください。", "Откройте ссылку для входа и введите этот код, чтобы авторизоваться.", "Abra a URL de login e insira este código para autorizar."],
  callback: ["回调地址", "Callback URL", "コールバック URL", "URL обратного вызова", "URL de retorno"],
  callbackHint: ["若浏览器完成授权后未自动返回，请粘贴地址栏中的完整回调地址。", "If authorization does not finish automatically, paste the complete callback URL from your browser.", "認証が自動で完了しない場合、ブラウザーのアドレス欄にある完全なコールバック URL を貼り付けてください。", "Если авторизация не завершилась автоматически, вставьте полный URL обратного вызова из адресной строки.", "Se a autorização não for concluída automaticamente, cole a URL de retorno completa do navegador."],
  callbackInvalid: ["请输入包含当前 state 以及 code 或 error 的完整回调地址。", "Enter a complete callback URL containing the current state and a code or error.", "現在の state と code または error を含む完全なコールバック URL を入力してください。", "Введите полный URL обратного вызова с текущим state и параметром code или error.", "Insira a URL de retorno completa contendo o estado atual e um código ou erro."],
  submit: ["提交回调", "Submit callback", "コールバックを送信", "Отправить обратный вызов", "Enviar URL de retorno"],
  submitting: ["正在提交…", "Submitting…", "送信中…", "Отправка…", "Enviando…"],
  submitted: ["回调已提交，正在等待授权结果。", "Callback submitted. Waiting for authorization.", "コールバックを送信しました。認証結果を待っています。", "Обратный вызов отправлен. Ожидание результата авторизации.", "URL de retorno enviada. Aguardando autorização."],
  retry: ["重新登录", "Retry sign-in", "ログインを再試行", "Повторить вход", "Tentar login novamente"],
  expires: ["链接有效期至", "Link expires at", "リンクの有効期限", "Ссылка действует до", "O link expira às"],
} as const satisfies Record<string, BespokeEntry>;

export type PluginOAuthMessage = keyof typeof messages;
const { ptBR, text } = createBespokeI18n(messages);
export const pluginOAuthPtBR = ptBR;
export const pluginOAuthText = text;
