- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Usage collection reliability under load and in the background**: Fixed dropped usage records caused by high load, transient network issues, or background throttling. On macOS, an active collection assertion now prevents App Nap throttling while collecting; queue pulls and database writes retry automatically on failure, and pulled messages are flushed safely before switching targets or shutting down.

## Changed

- Updated the bundled CPA kernel to `8.1.40`.
- **Usage queue import performance**: Reduced queue message parsing overhead and shortened SQLite write lock duration, easing resource usage and lock contention during high-frequency usage imports.
- **Default usage queue retention**: Raised the bundled CPA default `redis-usage-queue-retention-seconds` from `60` to `3600` seconds and preserved the local setting automatically to avoid unintended fallback. In the visual config editor, a value of `0` is displayed as the kernel default of `60` seconds.

## Added

- **Antigravity 2.43.0 and 2.43.1 isolated copy support**: Added support for building isolated copies of Antigravity `2.43.0` and `2.43.1` on Windows and macOS (Apple Silicon and Intel), including verification and bundling of Windows desktop helper binaries.
