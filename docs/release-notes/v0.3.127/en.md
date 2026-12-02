- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Community Ranking live status & snapshot totals**: Fixed stale header totals drifting out of sync with the Participation & Sync drawer after new usage or scheduled uploads, and fell back to `response_model` when `model` is missing or `unknown` so valid usage is not dropped. Also fixed the localized warm-up notice for `leaderboard_unavailable` and kept refreshed local status when manual refresh fails to fetch the cloud board.
- **Auth Files quota layout**: Fixed narrow-container column breakpoints and wide-row sizing in the quota list, hid empty progress bars and placeholder dashes on non-percentage informational rows, and removed line truncation on quota details.

## Changed

- **Community Ranking display & sync resilience**: Labeled header totals as UTC Today and added a drawer note explaining official catalog filtering and cloud aggregation delay; unified token and request count units to `K / M / B / T` across all locales; restored reporting client icons next to leaderboard participants with updated styling; added concurrent request coalescing, `Retry-After` rate-limit gating, and manual upload recovery for temporarily disabled seats.
- **Antigravity copy rebuild guard**: Blocked rebuilding the isolated Antigravity CPA copy while it is running to prevent overwriting active files, and revealed the `.app` bundle directly in Finder when opening the copy directory on macOS.

## Added

- **macOS Apple Silicon support for isolated Antigravity CPA copy**: Added one-click isolated Antigravity CPA copy building on macOS Apple Silicon under Agents → Antigravity for installed Antigravity `2.35.1`, `2.35.2`, and `2.36.0`, including checksum-verified Electron assembly, patching, and ad-hoc code signing verification (Intel macOS is not yet supported).
