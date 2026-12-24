#[repr(usize)]
#[derive(Clone, Copy)]
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) enum NativeText {
    OpenMainWindow = 0,
    Quit = 1,
    CoreStatusWorking = 2,
    CoreStatusNotInstalled = 3,
    CoreStatusRunning = 4,
    CoreStatusStopped = 5,
    CoreStatusChecking = 6,
    Working = 7,
    StopCore = 8,
    StartCore = 9,
    RestartCore = 10,
    TooltipCoreWorking = 11,
    TooltipCoreNotInstalled = 12,
    TooltipCoreRunning = 13,
    TooltipCoreStopped = 14,
    TooltipCoreOperationFailed = 15,
    OperationFailed = 16,
}

const TEXTS: [[&str; 17]; 7] = [
    [
        "打开主界面", "退出", "内核状态：处理中", "内核状态：未安装", "内核状态：运行中",
        "内核状态：已停止", "内核状态：正在检查", "处理中...", "停止内核", "启动内核", "重启内核",
        "EasyCLIProxyAPI · 内核处理中", "EasyCLIProxyAPI · 内核未安装", "EasyCLIProxyAPI · 内核运行中",
        "EasyCLIProxyAPI · 内核已停止", "EasyCLIProxyAPI · 内核操作失败", "操作失败",
    ],
    [
        "開啟主介面", "退出", "核心狀態：處理中", "核心狀態：未安裝", "核心狀態：執行中",
        "核心狀態：已停止", "核心狀態：正在檢查", "處理中...", "停止核心", "啟動核心", "重新啟動核心",
        "EasyCLIProxyAPI · 核心處理中", "EasyCLIProxyAPI · 核心未安裝", "EasyCLIProxyAPI · 核心執行中",
        "EasyCLIProxyAPI · 核心已停止", "EasyCLIProxyAPI · 核心操作失敗", "操作失敗",
    ],
    [
        "メイン画面を開く", "終了", "コア状態：処理中", "コア状態：未インストール", "コア状態：実行中",
        "コア状態：停止済み", "コア状態：確認中", "処理中...", "コアを停止", "コアを起動", "コアを再起動",
        "EasyCLIProxyAPI · コア処理中", "EasyCLIProxyAPI · コア未インストール", "EasyCLIProxyAPI · コア実行中",
        "EasyCLIProxyAPI · コア停止済み", "EasyCLIProxyAPI · コア操作失敗", "操作に失敗しました",
    ],
    [
        "Открыть главное окно", "Выход", "Статус ядра: обработка", "Статус ядра: не установлено",
        "Статус ядра: работает", "Статус ядра: остановлено", "Статус ядра: проверка", "Обработка...",
        "Остановить ядро", "Запустить ядро", "Перезапустить ядро",
        "EasyCLIProxyAPI · Ядро в процессе обработки", "EasyCLIProxyAPI · Ядро не установлено",
        "EasyCLIProxyAPI · Ядро работает", "EasyCLIProxyAPI · Ядро остановлено",
        "EasyCLIProxyAPI · Сбой операции с ядром", "Операция не удалась",
    ],
    [
        "Abrir janela principal", "Sair", "Status do núcleo: processando",
        "Status do núcleo: não instalado", "Status do núcleo: em execução", "Status do núcleo: parado",
        "Status do núcleo: verificando", "Processando...", "Parar núcleo", "Iniciar núcleo",
        "Reiniciar núcleo", "EasyCLIProxyAPI · Núcleo processando", "EasyCLIProxyAPI · Núcleo não instalado",
        "EasyCLIProxyAPI · Núcleo em execução", "EasyCLIProxyAPI · Núcleo parado",
        "EasyCLIProxyAPI · Falha na operação do núcleo", "Falha na operação",
    ],
    [
        "Ana pencereyi aç", "Çıkış", "Çekirdek durumu: İşlem sürüyor", "Çekirdek durumu: Kurulu değil",
        "Çekirdek durumu: Çalışıyor", "Çekirdek durumu: Durduruldu", "Çekirdek durumu: Denetleniyor",
        "İşlem sürüyor...", "Çekirdeği durdur", "Çekirdeği başlat", "Çekirdeği yeniden başlat",
        "EasyCLIProxyAPI · Çekirdek işlem yapıyor", "EasyCLIProxyAPI · Çekirdek kurulu değil",
        "EasyCLIProxyAPI · Çekirdek çalışıyor", "EasyCLIProxyAPI · Çekirdek durduruldu",
        "EasyCLIProxyAPI · Çekirdek işlemi başarısız oldu", "İşlem başarısız oldu",
    ],
    [
        "Open Main Window", "Quit", "Core status: Working", "Core status: Not installed",
        "Core status: Running", "Core status: Stopped", "Core status: Checking", "Working...",
        "Stop Core", "Start Core", "Restart Core", "EasyCLIProxyAPI · Core working",
        "EasyCLIProxyAPI · Core not installed", "EasyCLIProxyAPI · Core running",
        "EasyCLIProxyAPI · Core stopped", "EasyCLIProxyAPI · Core operation failed", "Operation failed",
    ],
];

pub(crate) fn native_text(locale: &str, text: NativeText) -> &'static str {
    let idx = match ecpa_core::normalize_app_locale(locale) {
        "zh-CN" => 0, "zh-TW" => 1, "ja" => 2, "ru" => 3, "pt-BR" => 4, "tr" => 5, _ => 6,
    };
    TEXTS[idx][text as usize]
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn native_operation_failed(locale: &str, summary: &str) -> String {
    let sep = if matches!(ecpa_core::normalize_app_locale(locale), "en" | "pt-BR" | "tr") { ": " } else { "：" };
    format!("{}{sep}{summary}", native_text(locale, NativeText::OperationFailed))
}
