- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 修复

- **Windows 桌面版窗口缩放时的界面裁切**：修复在 Windows 桌面版拖动调整窗口大小或发生高 DPI 缩放变化时，主界面视图可能被裁切或未及时铺满窗口的问题；缩放期间直接按实际物理客户区尺寸同步主视图边界，并在结束拖拽、切换显示器或 DPI 后校验刷新，避免界面错位。

## 优化

- 内置 CPA 内核更新至 `8.1.41`。
