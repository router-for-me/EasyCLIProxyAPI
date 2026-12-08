- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Fixed inflated usage totals caused by concurrent rollup writes**: Serialized usage rollup synchronization inside an immediate write transaction and re-checked the checkpoint before applying increments so parallel queries and background ingestion no longer double-count new events; existing databases automatically rebuild accurate rollups on upgrade.
- **Fixed layout cascade and tabbed header issues across pages**: Restored flex layout and cascade order on Usage Overview and secondary pages, eliminated vertical scroll jitter and right-edge clipping on horizontal tab bars, and structured narrow-viewport wrapping for tabbed page headers.

## Changed

- **Refined the collapsed sidebar rail with flyout menus**: Improved icon rail alignment and focus management when the sidebar is collapsed, adding hover/click flyout menus for grouped pages and installed plugins with arrow-key and `Esc` navigation.

## Added

- **Added the Total Cost leaderboard and local UTC window hints**: Added the **Total Cost** board (estimated USD spend from official catalog default reference prices) to Community Ranking, updated the Overall composite score description (40 usage / 28 reliability / 18 responsiveness / 14 cache efficiency), and displayed the corresponding local timezone start/end window in the UTC Today tooltip.
