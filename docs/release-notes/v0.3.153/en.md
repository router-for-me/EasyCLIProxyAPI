- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Fixed missing config diagnostics when the built-in CPA core fails to start**: When the local built-in core fails to start, redacted configuration diagnostics are extracted from the latest startup attempt and shown in a "Core failed to start" dialog with direct access to Configuration Management (plus an "Open configuration folder" action on desktop), and the Kernel status panel displays the failure details directly.
- **Fixed the Model Health Check dialog close buttons ignoring clicks in some WebViews**: On the API Access page, close buttons now fall back to completed primary pointer press/release handling when clicks are intercepted before reaching the dialog portal, while keeping keyboard and assistive input support intact.
- **Fixed remark collisions and lost remarks when routes share an API key**: Separate routes sharing the same API key no longer inherit each other's remarks (falling back to key-only lookup only for legacy entries without a record hash), and reordering or changing route priorities migrates attached remarks along with their entries.
- **Fixed standalone WebUI trusted-proxy CIDR matching and Linux KDE SOCKS proxy detection**: Standalone WebUI now normalizes IPv4-mapped IPv6 CIDRs (such as `::ffff:x.x.x.x`) during parsing and matching, and scheme-less KDE SOCKS proxy entries on Linux now default to `socks5://` instead of HTTP.
- Fixed long plugin names overflowing horizontally and squeezing the close button in uninstall confirmation dialogs, and fixed wrapped credential filter rows on the Auth Files page not sizing to their content.

## Changed

- **Updated bundled CPA core**: Updated the bundled CLIProxyAPI core from `8.1.29` to `8.1.31`.
- **Improved sensitive-word RE2 pattern validation and editing**: Configuration Management and the Sensitive Words page now validate RE2 patterns before saving (highlighting invalid rows inline and jumping to the offending field in visual mode), the Sensitive Words page now includes the RE2 pattern replacement editor, and Antigravity cloud sensitive-word rules now include a replacement for `Follow Microsoft content policies.`.
