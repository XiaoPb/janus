# 开发指南

1. 在 [项目地图](../../PROJECT_STRUCTURE.md) 找到改动所属 crate；读 [开发边界](../../AGENTS.md)，用 `git status -sb` 确认已有改动。普通开发复用当前检出，勿覆盖其他任务。
2. Windows 准备 rustup、VS 2022 C++ 桌面开发工具及 Windows SDK。根目录的 [工具链](../../rust-toolchain.toml) 约束版本。其他平台依赖见 [桌面工作流](../../.github/workflows/desktop.yml) 和 [跨平台清单](../upgrade/34-cross-platform-desktop.md)。
3. 在仓库根执行：

```sh
rustup show active-toolchain
cargo check -p janus-ui --locked
cargo run -p janus-ui --locked
cargo build --locked --release -p janus-ui
```

Windows 发布构建使用 `target/release/janus-ui.exe`。普通启动连接真实后端；打包、签名和启动是独立步骤，见 [发布记录](../upgrade/README.md)。

## 改动顺序

- 新协议：定义分帧、字段、错误恢复及命令回执，写分包/粘包测试，再接应用服务与页面。参考 [命令声明](../specs/28-command-workspace-schema.md)。
- 新页面：确定会话所有者和状态栏来源；复用组件与令牌，核对双语、窄窗、分窗和关闭回收。完整页面在 [screens](../screens/README.md) 增加 README 和 technical。
- 改动合入前按 [测试分层](testing.md) 复验。行为更新写指南，未完成方案写 specs，版本记录写 upgrade；提交时只暂存本次文件。
