- Если у вас есть вопросы, предложения или сообщения об ошибках, напишите нам в [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) или [Discord](https://discord.gg/PxvX4D9kgs) — мы постараемся обработать их как можно скорее.

## Исправлено

- Устранены ложные срабатывания при поиске агентов в Windows на заглушках `Microsoft\WindowsApps`, `copilot-shim` из VS Code, стороннем `Scripts\pi.exe` из Python и основном GUI-бинарнике OpenCode Desktop (при наличии встроенного `opencode-cli.exe` теперь выбирается именно он).

## Улучшено

- **Расширенный поиск CLI**: добавлено автоматическое сканирование каталогов mise, asdf, n, nvm, fnm (включая каталог псевдонимов по умолчанию в Windows), Scoop, Yarn, pnpm, Go и пользовательских скриптов Python; при запуске GUI на macOS и Linux подтягивается `PATH` оболочки входа, а при чтении `PATH` из реестра Windows поддерживается рекурсивное раскрытие вложенных переменных окружения.
- **Дополнительные пути установки и конфигурации агентов**: добавлены типовые и задаваемые через переменные окружения пути для Claude Code, отдельного установщика Codex в Windows, OpenCode (`OPENCODE_INSTALL_DIR` и `XDG_BIN_DIR`), Antigravity CLI (`~/.gemini/bin`), VS Code Copilot (резервный поиск в стандартных каталогах приложений), Kimi Code, Grok Build и Pi, а также поддержка профилей конфигурации Oh My Pi.
- **Улучшенное определение Claude Desktop**: в Windows добавлено определение через Squirrel, Program Files, реестр, расширенные пакеты MSIX/AppX и каталоги данных; в Linux поддержано определение по каталогу данных и откат к `~/.config` хоста в среде Flatpak.
