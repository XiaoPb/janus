# 12 - Janus GPUI 重构：构建与打包

> 说明：Janus 从 Tauri + React 重构为 GPUI + Rust 原生应用后，构建与打包流程完全基于 Rust 工具链与 Windows 原生机制。本文档覆盖 dev loop、release profile、Windows 资源与安装包、代码签名、自动更新、与旧 Tauri app 的并行发布，以及 CI/CD 要点。
> 前置阅读：[02-architecture.md](../architecture/02-architecture.md)、[10-tools.md](../specs/10-tools.md)、[11-migration.md](11-migration.md)。

---

## 便携版录制目录

默认录制目录为可执行文件旁的 `data\`，即由 Rust [`std::env::current_exe()`](https://doc.rust-lang.org/std/env/fn.current_exe.html) 定位正在运行的程序，再按需建目录；不会以快捷方式的工作目录为基准。Windows 在实际写入时检查权限，构建不赋予目录权限，不请求管理员运行。Microsoft [建议桌面应用用正常权限运行](https://learn.microsoft.com/en-us/windows/win32/secbp/running-with-administrator-privileges)，且[不把用户数据写进 Program Files](https://learn.microsoft.com/en-us/windows/win32/shell/sec-shell)。若程序放在受保护或只读目录，请在设置中选择可写的本地目录；安装版可由部署方案选用每用户应用数据目录。Janus 不自动切换目录或复制历史文件。协议 CSV 位于 `data/<功能>`；手动启用的终端收发日志默认位于 `log/<uart|ble|tcp|mqtt>`，各传输独立命名。文本文件为 .log（ASCII 安全转义），原始文件为 .dat（字节不转码，保留 .idx 索引）；BLE 与 MQTT 另存特征或主题的旁路索引。若已配置其他本地保存根，日志位于该根的 log 子目录。只有用户开始记录时才写日志，不因打开会话、重新连接或切换标签自动启动。

## 1. Rust 构建命令

### 1.1 常用命令

```bash
# 检查
$ cargo check

# 运行（GPUI 原生窗口，仅 Windows）
$ cargo run --bin Janus

# 运行带日志
$ RUST_LOG=debug cargo run --bin Janus

# 单元测试
$ cargo test --workspace

# 指定 crate 测试
$ cargo test -p janus-tools

# 格式与静态检查
$ pwsh -NoProfile -File scripts/check-format.ps1
$ cargo clippy --workspace --all-targets -- -D warnings
```

### 1.2 Dev loop

重构阶段的推荐开发循环：

1. `cargo check` 快速编译验证。
2. `cargo run --bin Janus` 启动 GPUI 窗口验证 UI。
3. `cargo test -p <crate>` 针对当前修改的 crate 跑测试。
4. `cargo clippy` 提交前清理 warning。

### 1.3 Release profile

项目根目录 `Cargo.toml`：

```toml
[profile.release]
opt-level = 3
lto = "thin"
codegen-units = 16
strip = true
panic = "abort"

# 可选：进一步缩减体积
[profile.release-opt]
inherits = "release"
lto = true
codegen-units = 1
```

发布包使用 `cargo build --release`。

---

## 2. Windows 打包

### 2.1 应用图标

- **窗口图标**：256×256 `.ico`，包含 16/24/32/48/64/128/256 多尺寸。
- **任务栏/托盘图标**：单独提供 16×16 与 24×24 资源。
- **GPUI 加载方式**：
  ```rust
  cx.open_window(
      WindowOptions {
          window_bounds: Some(WindowBounds::Windowed(bounds)),
          ..Default::default()
      },
      |cx| cx.new_view(|cx| AppRoot::new(cx)),
  )
  .unwrap();
  ```
  图标通过平台资源文件或运行时 `AssetSource` 加载，具体方式见 [07-icons-assets.md](../specs/07-icons-assets.md)。

### 2.2 资源文件

打包时一并携带：

```
resources/
├── fonts/
│   └── Inter-VF.ttf
├── icons/
│   └── app.ico
├── i18n/
│   ├── en-US.ftl
│   └── zh-CN.ftl
└── manifest.xml
```

`build.rs` 示例：

```rust
use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=resources/manifest.xml");
    println!("cargo:rerun-if-changed=resources/icons/app.ico");

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let manifest = PathBuf::from("resources/manifest.xml");
    let icon = PathBuf::from("resources/icons/app.ico");

    embed_resource::compile("resources/Janus.rc", embed_resource::NONE)
        .manifest_optional(&manifest)
        .icon(&icon);
}
```

### 2.3 Windows 清单（manifest）

`resources/manifest.xml`：

```xml
<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity
      version="2.0.0.0"
      processorArchitecture="*"
      name="Arke.Janus"
      type="win32" />
  <description>Janus - Device communication workbench</description>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity
          type="win32"
          name="Microsoft.Windows.Common-Controls"
          version="6.0.0.0"
          processorArchitecture="*"
          publicKeyToken="6595b64144ccf1df"
          language="*" />
    </dependentAssembly>
  </dependency>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}" />
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
```

清单要点：

- `dpiAwareness = PerMonitorV2`：高分屏适配。
- `supportedOS`：声明支持 Windows 10/11。
- `Common-Controls v6`：现代控件样式。

### 2.4 可执行文件

构建产物：

```
target/release/Janus.exe
```

依赖 DLL：

- GPUI 依赖的 Vulkan / DirectX runtime。
- 串口访问可能需要 `setupapi.dll` 等系统 DLL。

发布时把 `.exe` 与 `resources/` 一起放入安装目录：

```
C:\Program Files\Arke\Janus\
├── Janus.exe
├── resources\
└── locales\
```

### 2.5 安装包方案

#### 方案 A：NSIS（推荐快速落地）

- 使用 `cargo-make` 或 `cargo-wix` 之外的 NSIS 脚本。
- 模板 `installer.nsi`：
  - 安装路径选择。
  - 创建开始菜单快捷方式。
  - 写入卸载信息到注册表。
  - 可选：安装 VC++ Redistributable。
- 优点：脚本轻量、社区成熟。

#### 方案 B：MSI（推荐企业部署）

- 使用 `cargo-wix` 生成 MSI。
- 配置 `wix/Janus.wxs`：
  - 组件、文件、快捷方式。
  - 升级表（UpgradeCode 固定）。
  - 安装 Scope（perMachine）。
- 优点：与 Windows 生态集成好，支持 GPO 静默安装。

#### 方案 C：单 exe（便携版）

- `cargo build --release` 后直接把 `Janus.exe` 与资源文件打包成 zip。
- 适合内测、产线工具分发。
- 注意：仍需附带运行时依赖说明。

---

## 3. 代码签名

### 3.1 签名对象

- `Janus.exe`
- 安装包（`.msi` / `.exe`）
- 自动更新包（`.zip` 或 `.exe`）

### 3.2 签名工具

使用 Windows SDK `signtool`：

```powershell
signtool sign /fd sha256 /a /tr http://timestamp.digicert.com /td sha256 Janus.exe
signtool sign /fd sha256 /a /tr http://timestamp.digicert.com /td sha256 Janus-2.0.0-setup.exe
```

### 3.3 证书管理

- 开发/CI 使用 EV 或 OV 代码签名证书。
- CI 中证书私钥通过 GitHub Actions Secrets / Azure Key Vault / HSM 注入。
- 本地调试可使用测试证书，但不可发布。

### 3.4 签名验证

```powershell
Get-AuthenticodeSignature "Janus.exe"
```

---

## 4. 自动更新策略

### 4.1 更新服务器

- 复用或改造旧 Tauri 的更新 JSON 端点：`https://update.arke.dev/Janus/latest.json`。
- 新格式兼容 Tauri updater JSON，同时新增 `platform` 与 `edition` 字段区分旧版/新版。

示例 `latest.json`：

```json
{
  "version": "2.0.1",
  "edition": "gpui",
  "notes": "Fix loopback latency calculation",
  "pub_date": "2026-12-12T10:00:00Z",
  "platforms": {
    "windows-x86_64": {
      "signature": "...",
      "url": "https://update.arke.dev/Janus/2.0.1/Janus-2.0.1-x64.msi"
    }
  }
}
```

### 4.2 客户端更新流程

1. 启动后后台轮询 `latest.json`（每天一次，或手动检查）。
2. 对比本地版本 `2.0.0` 与远端 `2.0.1`。
3. 下载安装包到临时目录。
4. 校验签名/哈希。
5. 提示用户重启安装；企业版可配置静默更新。

### 4.3 与旧 Tauri app 的隔离

- 新版 `edition: gpui` 与旧版 `edition: tauri` 使用**不同的更新通道**。
- 防止旧版用户被错误推送 GPUI 包。

---

## 5. 与旧 Tauri app 的并行发布策略

### 5.1 版本号

- 旧 Tauri app 停在 1.x 线（例如 `1.5.x`）。
- 新 GPUI app 从 `2.0.0` 开始，语义明确。
- 版本号统一采用 `MAJOR.MINOR.PATCH`，与 Tauri 版本无关。

### 5.2 用户数据隔离

| 项目 | 旧 Tauri app | 新 GPUI app |
|---|---|---|
| 应用标识 | `com.arke.Janus` | `com.arke.Janus.gpui` |
| 数据目录 | `%APPDATA%\com.arke.Janus` | `%APPDATA%\Arke\Janus` |
| 日志目录 | `%APPDATA%\com.arke.Janus\logs` | `%LOCALAPPDATA%\Arke\Janus\logs` |
| 设置文件 | `settings.json` | `settings.toml` / SQLite |
| 产测/缓冲文件 | 用户指定目录 | 用户指定目录（默认子目录独立） |

- 新应用在首次启动时提供「从旧版导入设置与设备列表」的可选向导。
- 不自动删除旧版数据，避免用户回退时丢失配置。

### 5.3 安装包命名

```
Janus-2.0.0-windows-x64.msi
Janus-2.0.0-windows-x64-setup.exe
Janus-2.0.0-windows-x64-portable.zip
```

旧版安装包保持原名：

```
Janus-1.5.3.exe
```

### 5.4 发布渠道

- 稳定版：面向所有用户。
- 测试版（beta）：`2.1.0-beta.1`，独立更新通道。
- 内部版（nightly）：CI 产物，不进入自动更新。

---

## 6. CI/CD 要点

### 6.1 GitHub Actions 工作流示例

```yaml
name: Build and Release

on:
  push:
    tags:
      - 'v*'

jobs:
  build-windows:
    runs-on: windows-latest
    steps:
      - uses: actions/checkout@v4

      - name: Install Rust
        uses: dtolnay/rust-toolchain@stable

      - name: Cache cargo
        uses: Swatinem/rust-cache@v2

      - name: Build release
        run: cargo build --release --bin Janus

      - name: Run tests
        run: cargo test --workspace

      - name: Build installer (MSI)
        run: cargo wix --no-build --output target/wix/Janus-${{ github.ref_name }}-x64.msi

      - name: Sign artifacts
        env:
          CERTIFICATE_BASE64: ${{ secrets.CODE_SIGN_CERT_BASE64 }}
          CERTIFICATE_PASSWORD: ${{ secrets.CODE_SIGN_PASSWORD }}
        run: |
          [System.IO.File]::WriteAllBytes("cert.pfx", [Convert]::FromBase64String($env:CERTIFICATE_BASE64))
          signtool sign /fd sha256 /f cert.pfx /p $env:CERTIFICATE_PASSWORD /tr http://timestamp.digicert.com /td sha256 target/release/Janus.exe
          signtool sign /fd sha256 /f cert.pfx /p $env:CERTIFICATE_PASSWORD /tr http://timestamp.digicert.com /td sha256 target/wix/*.msi

      - name: Upload artifacts
        uses: actions/upload-artifact@v4
        with:
          name: windows-release
          path: |
            target/release/Janus.exe
            target/wix/*.msi
```

### 6.2 关键点

- **仅 Windows runner**：GPUI 当前只支持 Windows。
- **缓存 cargo**：使用 `rust-cache` 加速编译。
- **测试在打包前**：避免发布未通过测试的版本。
- **签名在打包后**：先构建安装包再签名。
- **产物校验**：上传前计算 SHA-256，写入 `SHA256SUMS.txt`。
- **自动更新 JSON 生成**：发布成功后由工作流推送 `latest.json` 到更新服务器。

### 6.3 发布前 checklist

- [ ] `Cargo.toml` 版本号已更新。
- [ ] `CHANGELOG.md` 已更新。
- [ ] 所有测试通过。
- [ ] Release profile 构建成功。
- [ ] 图标、manifest、资源文件已嵌入。
- [ ] 安装包可正常安装/卸载。
- [ ] 可执行文件与安装包已代码签名。
- [ ] 自动更新 JSON 已生成并上传。
- [ ] 旧版数据目录未冲突。

---

## 7. 体积与性能优化

- 使用 `strip = true` 与 `lto` 减小 release 体积。
- 拆分 crate，避免单个 crate 导致全量重编。
- 资源文件按需打包，大字体/图标使用子集化。
- 发布前使用 `cargo bloat` 分析二进制体积。

---

## 8. 关联文档

- [01-project-setup.md](../specs/01-project-setup.md) 仓库结构、crate 分层、依赖规则
- [02-architecture.md](../architecture/02-architecture.md) L0/L1/L2/L3 架构与数据流
- [07-icons-assets.md](../specs/07-icons-assets.md) 图标、字体、应用资源方案
- [10-tools.md](../specs/10-tools.md) 工具箱插件化设计
- [11-migration.md](11-migration.md) 旧代码迁移策略与发布节奏
