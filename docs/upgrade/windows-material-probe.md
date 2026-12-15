# Windows 原生材质实验验收（默认关闭）

只对本进程设置 `JANUS_NATIVE_BACKDROP_PROBE=1` 和 `JANUS_BACKEND=mock`，使用 `--probe-native-backdrop` 启动 Janus（不要加隐藏窗口的 smoke 参数），将标准错误重定向到临时文件。该模式使用默认偏好，「保存」也只应用于内存。关闭实验窗口后，正常启动不带实验变量的进程。不要修改系统设置、注册表或用户配置文件。

- 仅使用 GPUI 提供的当前窗口句柄。锁定版本 gpui-pre-windows / gpui-pre-d3d11 0.3.16 将 WS_EX_NOREDIRECTIONBITMAP 与 DirectComposition 绑定使用同一开关；绑定失败会中止创建。此样式是版本相关的间接证据，不是通用交换链查询。升级时须重审；不要靠强设样式通过检测。
- 必须通过 DWM 合成、系统高对比关闭、高级效果开启、属性可读写与回读匹配、壳层文字对比度预算。SYSTEMBACKDROP_TYPE 是 Windows 11 build 22621+ 的能力；按属性支持判定而非猜版本。任一条件失败，按不透明底色绘制。Glass 保持应用内效果，不开启系统透明。
- 在「设置 / 外观」应用纯色、Mica、Mica Alt、亚克力、纯色、Glass。检查日志的 HWND 与测试窗口一致，前三种原生请求目标分别为 2、4、3；接受时记录实际回读、ex_style、系统开关及壳层 alpha。退出原生模式需回读 1 并恢复原深浅框设置。若系统不支持读回，则仅记录降级，不算通过。
- 对浅、深色分别截图。窗口置于两种不同色块上方，活动和失焦分别对照。Acrylic 看后方色块变化；Mica 系列取桌面壁纸，不以穿透下层窗口为标准。检查两行顶栏、侧栏、工作区外框共用底色，工作区、状态栏、弹窗保持不透明。检查标题拖动、Tab 切换及弹窗点击空白关闭。
- 开启应用内高对比验证降级；另起测试进程附加 `GPUI_DISABLE_DIRECT_COMPOSITION=1` 验证 HWND 路径拒绝原生请求。一次只运行一个测试实例。若环境已有高对比或系统透明关闭，确认没有启用原生请求。仅凭日志或离屏截图不能证明系统材质可见；没有实机截图与负测前不应默认启用。

### 根表面透明度复验

gpui-component 0.13 的 WindowState::style 会在 Janus 下方绘制不透明的主题背景。若外壳使用相同 RGB，改变其 Alpha 也不会改变最终像素。gpui-base 的 Root 在插件之后应用自身样式，因此仅在 Windows 探针窗口将 Root 的背景覆盖为透明，不改共享主题。看到 `JANUS_BACKDROP_PROBE kit_root=transparent` 只表示已设置覆盖，不能证明合成成功。

复验时等待该标记及页面稳定。在同一窗口、相同主题和焦点下，对比纯色、Mica、Mica Alt、Acrylic、再回纯色。1024×720 逻辑尺寸下取标题空白区 (222,12) 到 (290,36)，按实际 DPI 缩放，避开文字、悬停和窗口边缘。记录各通道中位数及回切误差，同时核对不透明工作区。若变化未超过回切误差，仍记为未证实。禁用 DirectComposition 的对照进程和高对比模式须保持不透明回退。移除探针变量重新启动即恢复默认路径。



### Windows 应用默认材质

2026-12-14 在受支持的 Windows 上将 Mica Alt 作为没有已保存材质选择时的默认值。普通 Windows 构建不需要探针环境变量；非 Windows 默认纯色，Windows 渲染环境不满足条件或启用高对比时实际使用纯色，原选择保留。Mica 和显式选择的 Acrylic 已进入普通发布路径，不作为默认；旧 Acrylic 选择不自动启用。后续实窗证据及边界见 [主题系统执行计划](../specs/17-theme-system-execution.md)。设置页提示的是 Windows 是否接受请求，不把它当作像素证明。设置不修改系统主题或壁纸；工作区和状态栏保持不透明。

公开 Win32 合成属性以 Windows 11 build 22621 为 API 支持起点，实测为 build 26300：[微软 DWM 文档](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwm_systembackdrop_type)。不凭 Windows 版本跳过合成能力、可读性或回读检查。
