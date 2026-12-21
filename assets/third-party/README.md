# 第三方库清单 / Third-party catalog

「设置 → 关于（与更新）」底部单独一栏「开源库」显示当前正式构建目标的直接和传递 Rust 运行依赖，以及随应用附带的图标资源。逐行展开可以离线查看不截断的许可证或版权声明。清单不计入开发依赖、构建工具、宿主过程宏、操作系统提供的库；可选 Lua 发布包才显示 Lua Worker 的额外依赖。计数对应可展开的条目而非唯一名称；一个库有多个实际版本时分别保留。资源没有可证实版本时标记为「内嵌资源」。

CI 每次先从锁定的依赖与随附资源重新生成目录，同一次构建的测试与打包仅使用工作流上传的同一份目录，不回写 Git。生成的目录与取回的许可证正文只写入忽略的 target/third-party/，均不进仓库。新增所选许可证标识或例外时需核实后纳入生成器；缺失正文或无法识别的选定条款不会被悄悄跳过。

本地首次编译或清理 target 后，先在仓库根目录生成目录：

```sh
cargo fetch --locked --target x86_64-pc-windows-msvc --target aarch64-apple-darwin --target x86_64-unknown-linux-gnu
python scripts/third-party-licenses.py
python scripts/third-party-licenses.py --offline --check
```

摘要显示此构建采用的许可证。上游以 OR 提供可选项时，优先采用有可识别原始正文的常见许可；同等时按脚本中的固定优先序（MIT、Apache-2.0 等）选一项。AND 的共同义务及所选 WITH 例外继续显示；原始表达式以及随库发布的许可证和声明始终在详情保留。这是构建清单的展示与归档策略，不是完整合规审查。

生成器以锁定的 Cargo 依赖树确定 Win x64、macOS ARM64、Linux x64 的实际运行依赖，并引用 crate 包内的许可证和声明（含嵌套许可证）。没有单独上游许可证文件时，显示明确标为「SPDX 参考正文」的完整参考文本，不将模板当作包专属版权声明。发布构建不访问网络加载许可证：仅将当前目标的条目和正文嵌入二进制。已有打包选项 `JANUS_WITH_LUA=true` 控制可选 Worker 条目。系统组件或未支持的目标平台不可据此清单推断。

Settings → About (& updates) → Open-source libraries lists the resolved direct and transitive Rust runtime dependencies and bundled icon assets for the current release target. The count is by name and version, not by unique name. The badge shows the chosen license; for OR, a known license with identifiable bundled text takes precedence, with a fixed permissive preference order for ties. The original declaration, all upstream documents and AND obligations are retained. Each row opens the offline license and notice text. Build tools, development dependencies, host proc macros and system-provided libraries are not listed. The extra Lua Worker rows appear only in Lua-enabled package builds. If the published crate provides no separate license file, the full SPDX reference is explicitly labelled and is not presented as a package-specific copyright notice. CI regenerates the catalog on every run and uses that one job artifact for tests and packaging; it never commits the result. The output and downloaded texts are ignored under target/third-party. Run the commands above before a first local build or after cleaning target. Offline generation requires a warm Cargo cache and any necessary SPDX reference-text cache. SPDX fallback is retrieved from a pinned SPDX License List Data revision only when the package does not provide the required full terms.
