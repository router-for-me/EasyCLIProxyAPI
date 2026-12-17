- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Fixed Model Health Check dialog controls staying disabled or unresponsive during model discovery**: On the API Access page, single-model and check-all buttons are no longer blocked while upstream model discovery is still loading or slow, allowing configured models to be probed immediately. Model discovery now enforces timeout and abort cancellation when closing the dialog or switching keys, and check/close actions are handled during event capture so bubbling cannot intercept clicks.

## Changed

- **Updated bundled CPA core**: Updated the bundled CLIProxyAPI core from `8.1.27` to `8.1.29`.
