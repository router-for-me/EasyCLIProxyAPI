- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Fixed model alias UI styling and input issues**: Resolved nested double borders, duplicate focus rings, and mismatched row heights on model alias inputs in credential settings, fixed dropdown toggle overflow in editable model pickers, fixed badge overflow, abrupt preview truncation, and uneven reasoning-effort grids in Model Aliases, and added IME composition guards to alias search, structured map entry, and inline account renaming.
- Improved off-state switch track contrast in light themes and centered the thumb vertically inside small switches.

## Changed

- **Refined the Version Management layout and status indicators**: Moved the shared Automatic Updates controls into a standalone bar with WebUI-specific wording so both version cards share a balanced layout, added up-to-date status indicators when no upgrade is pending, and unified the app card link to open the GitHub release page directly.
- **Moved kernel version selection into a dedicated dialog**: Clicking Choose Kernel Version on the Proxy Core card now opens a scrollable version picker dialog with Latest, Current, and Prerelease badges (supporting double-click to install), a bundled core install action inside the dialog, and accurate confirmation button labels when installing a selected version.
