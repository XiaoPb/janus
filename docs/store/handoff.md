# Janus Device Studio · Microsoft Store 提交交接

[English](handoff.en.md) · [发布者待填资料](owner-inputs.md) · [验收清单](submission-checklist.md)

本文件是 Partner Center 填表与验收草稿。方括号需替换为实测值或确认结果，不能直接提交。尚未制作或上传最终 MSIX，尚未完成 Store 认证。

## 可预填的资料

| 字段 | 已知值或下一步 |
| --- | --- |
| Store 产品名 | Janus Device Studio；应用界面仍为 Janus |
| Package Identity Name | `shenzhen.JanusDeviceStudio` |
| Package Identity Publisher | `CN=99979CCD-20FE-4481-8F2F-7020DE268D30` |
| PublisherDisplayName | `shenzhen` |
| Package Family Name / Store ID | `shenzhen.JanusDeviceStudio_kb51g4tdb27b0` / `9NGCJLQMC9J` |
| 发行平台 | Windows 桌面；首版 x64 建议，Arm64 等对应实测后再增 |
| 包构建版本 | 本地候选：提交 `2e92c12`，Windows x64，应用 `0.2.0`，MSIX `0.2.0.0`；已通过 MakeAppx 打包和内容检查，尚未 Store 安装或审核。先验证与 `0.2.0` 对应的 Win32 候选 `0.2.0.0`；若实际上传规则拒绝，再由发布者确认独立映射，不直接改应用显示版本 |
| 商品页 | [简体中文](listing.md) / [English](listing.en.md)；发布前删除候选包未包含的能力 |
| 隐私政策 | [中文公开地址](https://github.com/XiaoPb/janus/blob/master/docs/store/privacy.md) / [英文公开地址](https://github.com/XiaoPb/janus/blob/master/docs/store/privacy.en.md)；Partner Center 仅填一个 URL 时使用带双语切换的入口 |
| 项目支持 | [项目仓库](https://github.com/XiaoPb/janus) · [问题反馈](https://github.com/XiaoPb/janus/issues) · [反馈邮箱](mailto:lzh175603@163.com) |
| 分类与价格 | 开发人员工具（建议）；首发免费，不设限时试用或应用内购买 |

包身份字段来自现有 Partner Center 草稿。构建前逐项对照最新页面，不将认证账户 ID、SID、密码、访问令牌、私钥、PFX 或受邀人员地址写入仓库。

## 提交给认证人员的备注草稿

> Janus Device Studio 是面向嵌入式开发者的桌面设备调试工具，不要求 Janus 账号或生产凭据。首次使用会在主窗口内显示可离线阅读的完整隐私政策。阅读不会确认同意；同意后可在同一窗口使用调试功能。选择退出或关闭时不会打开调试工作区。将 Windows 系统浏览器连网即可验证公开政策地址，核心本地功能不需要网站可达才能操作。
>
> 无专用硬件时，用 [绘图测试 CSV](fixtures/synthetic-plot.csv) 打开绘图工作区，检查通道选择与缩放。只有评审环境已有可用的本机 TCP 回环端点或测试 Broker 时才扩展测试收发；基本验收不依赖测试服务器。使用随包脚本能力时，仅使用本机非个人样例。
>
> UART、BLE 和 OTA 需要兼容硬件；常规验收不要求刷写固件。GH 使用范围是调试硬件的非个人输出，不是采集、处理或诊断个人健康数据；应用不识别数据是否可关联到个人。本机 MCP第一次默认关闭，不是必测路径。Store 版由商店升级，不在关于页访问 GitHub Releases 检查更新。
>
> [Manifest 声明了 runFullTrust 时保留：应用以普通用户权限运行，需现有桌面传输/文件 API 访问串口、BLE、网络、用户选择的本地文件，以及随包的本机 Lua Worker；不借此请求管理员权限，不打包驱动。]

将 [绘图测试 CSV](fixtures/synthetic-plot.csv) 随认证备注提供，或在公开分支发布后把可下载链接贴入备注。逐句核对正式候选的实际行为后再粘贴。依据：[认证备注指南](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/manage-submission-options)。

## 素材生成单

- 宣传位可从[中英文功能图集](../readme/gallery.md)选用渲染图；商店送审仍按下列要求准备候选包原始截图。

- 使用实际安装的 Windows Store 候选窗口；没有候选之前，下列文件仅为占位清单。简中和英文各拍一套，建议 1920×1080 PNG；Microsoft 桌面截图最小 1366×768、每张上限 50 MB，上传时按各语言填有对应图片和说明的条目。见 [Store 截图规格](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/screenshots-and-images)。
- 取景顺序：`01-device-session.png` 设备收发与协议；`02-connection-manager.png` 连接管理；`03-waveforms.png` 本地样本波形；`04-automation.png` 命令序列。内部认证附件另取 `05-privacy-first-run.png` 同意页、`06-about-store.png` 商店版关于页，验证无 GitHub 更新入口。实际未纳入候选包的功能不截图。
- 使用合成或明确非个人数据，隐藏用户名、账户、设备地址、真实健康数据、路径、测试口令和凭据。不把占位图、调试版窗口或其他发行包截图当成 Store 版证据。
- 另备：[实际包图标与来源许可]、[应用主图，可选]、[双语发行说明]、[适用的第三方许可通知]；不要复制发行签名密钥。

## 公开首发及验收

1. 本机验证 Windows x64 候选包并采集真实截图。首发随包包含 Lua Worker 和 MCP；MCP 默认关闭。检查首启隐私确认、可写路径、Lua 样例和 MCP 主动开关。
2. 首次提交公开面向全部可用市场，不安排 Private audience 私测。基础价选 Free，不开启限时试用或应用内购买。商品页、候选包和 IARC 年龄问卷齐备后送审。
3. 上架后从实际商店安装，核实签名、商店更新、以及数据保留。后续收费另行设置，并验证试用与授权。
