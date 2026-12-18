# Microsoft Store / MSIX 提交检查清单

[English](submission-checklist.en.md) · [材料索引](README.md)

本目录提供公开隐私政策和商品页文案；[交接草稿](handoff.md) 提供已知身份、认证备注和素材单，[发布者待填资料](owner-inputs.md) 只列仍需确认的项目。当前仓库已有独立的 Windows 安装包和便携版流程；这不是 MSIX Manifest、打包脚本或商店提交。下列关卡需按实际候选包逐项完成。

## 1. Partner Center 与商品页

- [ ] 验证开发者账号；保留应用名称。从 Partner Center 复制包 Identity Name、Publisher、PublisherDisplayName，确认应用展示名称、账户类型、版权人和支持联系方式；不要从 GitHub 名称猜造身份。
- [ ] 填写适用的访问／收集／传输个人信息申报。Win32／Desktop Bridge 即使没有遥测也须准备隐私政策。发布后在未登录浏览器检查 [中文政策地址](https://github.com/XiaoPb/janus/blob/master/docs/store/privacy.md) 和 [英文政策地址](https://github.com/XiaoPb/janus/blob/master/docs/store/privacy.en.md) 为 200 且内容可读，测试应用链接。Partner Center 若更适合单一地址，使用有语言切换的政策页面；若审核对托管有特殊要求，将同一份文本发布在项目管理的公开 HTTPS 网站。应用 GitHub 路径与 Store 政策须保持同步。
- [ ] 填写简中与英文商品页文本、分类、支持链接、适用设备要求；每种提交语言至少提供描述和一张实际截图。核对各页面字数、图片规格、图标、logo；首发建议各备四张代表性窗口截图，禁止带账号、端点凭据、个人文件路径或真实健康记录。
- [ ] 按实情填 IARC 受众／年龄问卷、市场、可发现性和定价。建议首发免费，最终由发布者确认。以后可通过新提交更新价格；不要把改变价格当作对已获取用户追溯收费的方式。

依据：[提交字段](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/create-app-submission?pivots=store-installer-msix) · [商品页与图片](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/add-and-edit-store-listing-info) · [隐私和支持](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/support-info) · [定价](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/price-and-availability) · [Store 政策](https://learn.microsoft.com/en-us/windows/apps/publish/store-policies#105-personal-information)。

## 2. 候选包与 Store 特有差异

- [ ] 新建独立 Store MSIX 暂存目录和 Manifest，使用实际 Partner Center Identity 与经过验收的最低 Windows 版本、架构。建议首批做 Windows x64；Arm64 等待对应构建和原生验证，不能把 x64 当原生 Arm 兼容证明。放入可执行文件、必要资源和再分发许可。按需验证 Lua Worker／资源路径在打包后仍能工作，不打包本机配置、录制、密钥或签名材料。
- [ ] 版本使用四段数字、第四段 `0`。当项目主版本 ≥1 时可按 `X.Y.Z.0` 对齐；对于仍为 `0.x.y` 的项目版本，Microsoft 对 Windows 10/11 UWP 商店包明确要求首段非零；在实际 Win32 MSIX 上传规则确认前，为首包预留独立映射（建议 `1.0.0.0`），不要假定 `0.x.y.0` 已可提交。应用显示版本不因此改动。记录映射并按同一身份维持更新顺序，提交前由实际上传验证。
- [ ] 评估桌面 Win32 的中完整性（非管理员）方式。若以 full trust 打包，按 Manifest 规则声明 `runFullTrust`，在提交说明解释正常用户权限下的串口、BLE、网络和可选本机 Worker；仅声明候选实现真实需要的能力。不要为方便增加宽泛文件权限或安装驱动。
- [ ] 安装目录只读。能确认包族名的 Windows 包使用每用户的 `%LOCALAPPDATA%\Packages\<包族名>\LocalCache\Janus`，配置、MCP 信任与默认工作区都与独立版分开。无有效包族名或绝对用户数据目录时不选默认写入目录，不退回 EXE 或当前工作目录旁。不自动迁移独立版或旧文件；各发行版保留各自明确保存的自选根目录。验证卸载、升级、首次运行及同机 Store／非打包共存的目录行为。
- [ ] 按下方发行通道矩阵校验「关于与更新」可见操作及实际后台流量；不得只隐藏按钮却继续检查。隐私和支持链接在各通道仍可手动打开。Janus 的 GitHub 检查仅查询版本及打开对应发布页，不自行安装或替换程序。
- [ ] 商店签名与本地分发区分：Store 在认证通过后重新签署 MSIX；不等于替 GitHub 独立 MSIX 或 MSI/EXE 签名。侧载测试使用独立、可信的测试签名及测试机器；不把本机开发证书当成商店发布者证书。

### Windows 发行通道与更新验收矩阵

| 运行时分类 | 关于页与更新行为 | 默认写入目录 |
| --- | --- | --- |
| 系统明确返回无包身份（便携版、独立 EXE／MSI） | 现有 GitHub Releases 手动检查和发布页链接；用户启用时可自动检查 | 延用现有非打包默认值 |
| 已打包，系统报告签名类型 `None` / `Developer` / `Enterprise` | 与非打包版相同；不直接下载安装，不改变 Windows 的侧载与签名验证 | 能确认包族名时使用该包的 LocalCache；否则无默认根目录 |
| 已打包，系统报告签名类型 `Store` | 关于页不展示 GitHub 检查或自动检查设置；不访问 GitHub Releases；商店负责升级 | 能确认包族名时使用该包的 LocalCache；否则无默认根目录 |
| 包身份／签名类型查询失败，或 `System`／未知签名类型 | 不推断为非打包发行，禁用 GitHub 更新操作与调度 | 能确认包族名时使用该包的 LocalCache；否则无默认根目录 |

先判断 Windows 是否有包身份，再读取已打包应用的系统签名类型；不能用文件名、文件位置、PE 的 Authenticode 签名或环境变量替代。签名类型仅用于选择更新通道，不表示证书已被信任或允许安装。包类型、更新路径与实际页面可见性都要以真正安装的候选包复核；未运行 Store 认证包不可记为通过。

依据：[包身份检测](https://learn.microsoft.com/en-us/windows/win32/api/appmodel/nf-appmodel-getcurrentpackagefullname) · [Package.Current](https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.package.current) · [PackageSignatureKind](https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.packagesignaturekind) · [Store 托管更新](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/publish-update-to-your-app-on-store) · [MSIX 包要求与版本](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/app-package-requirements) · [Manifest 手工配置](https://learn.microsoft.com/en-us/windows/msix/desktop/desktop-to-uwp-manual-conversion) · [能力声明](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/app-capability-declarations) · [MSIX 容器与存储](https://learn.microsoft.com/en-us/windows/msix/msix-containerization-overview)。

## 3. 安装、数据和认证验收

- [ ] 使用干净的 Windows 测试环境，普通用户验收安装、启动、中文／英文、更新覆盖、卸载，可写目录和数据保留／移除行为。测试断网、无设备、取消权限及磁盘只读时的提示。检查托盘退出和 MCP 默认关闭、仅回环监听、撤销信任及客户端可能外发数据的说明。
- [ ] 用全新本机配置验证首屏隐私说明、双语政策链接和明确同意。无预选同意；仅打开链接、拒绝或关窗时不会进入工作区。确认接受标记只包含政策版本，保存在本机用户配置中；检查退出无拒绝记录、写入失败不进入、已有安装升级且没有有效标记时仍拦截。不把这个确认当成个人健康数据同意、自动分类或对第三方服务的授权。
- [ ] 用模拟或获准测试设备验证 UART、BLE、TCP、MQTT TLS/WSS；用本地例子验证 CSV、波形、录制、自动化和公开隐私链接。WACK 如可用可做预检，不替代 Partner Center 包验证及正式认证；对照[官方就绪清单](https://learn.microsoft.com/en-us/windows/apps/publish/store-readiness-checklist)。
- [ ] 在认证备注中提供不依赖专用硬件的可操作步骤：启动、打开公开隐私页、加载[合成 CSV](fixtures/synthetic-plot.csv)；仅在已有本机 TCP 回环或测试 Broker 时扩展测试收发；列明 BLE、串口和 OTA 的设备前提。默认不需要 Janus 账号，不提交生产凭据。
- [ ] GH 功能的发布范围只包括不含个人信息的硬件调试数据；录制和验收只用此类输入。通用解析器不能识别个人信息，也不可借此范围声明跳过真实数据流审查。若未来允许可关联个人的心率、血氧等健康信息，先进行单独的合规和产品审查。按 [Store 政策 10.5.4、10.5.5](https://learn.microsoft.com/en-us/windows/apps/publish/store-policies#105-personal-information) 验证安全处理与加密要求。在个人健康场景进入产品范围前，不得将采集、存储及传输纳入 Store 版；如未来有明确授权，再验证必要性、独立明示同意、存储安全、撤销／删除和出站控制。普通隐私首屏与关于链接都不是这类独立授权，文档也不构成合规验收。
- [ ] 提交前由发布者最终确认公开政策、市场、价格、声明和支持信息，并核对实际提交包的 SHA-256、版本、架构。正式发布后从 Store 安装／升级一次并检查应用页面与 Store 列表。

依据：[本地预检说明](https://learn.microsoft.com/en-us/windows/msix/package/packaging-uwp-apps#validate-your-app-package-locally) · [认证故障排查](https://learn.microsoft.com/en-us/windows/apps/publish/fix-submission-failures)。
