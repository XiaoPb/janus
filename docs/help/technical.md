# 应用帮助内容接入

`index.json` 的路径相对于 `docs/`，全部使用正斜杠。模块 ID 与章节 ID 不依赖界面语言和文件名。已经发布的 ID 不重用；重命名或迁移文件时保留 ID。根目录 `README.md` 仍是仓库入口；`docs/README.md` 是工程文档总索引，`docs/help/` 仅为用户帮助及其装载契约。

## 新模块接入

1. 已上线模块的中英文操作指南放在 `docs/help/modules/`；Lua 深入指南和 API 保留在 `docs/guides/lua/`。同一份 Markdown 供仓库中的用户 Wiki 与应用内帮助使用。
2. 在 `index.json` 注册双语标题、路径和锚点，并同步帮助首页与 Rust 编译时清单。只注册有真实内容的页面，保留已有页面 ID。
3. 用正式应用窗口截图放到 `docs/help/images/`，去除真实 IP、凭据、个人路径和设备标识；用示例数据时在文档说明。正文通过相对路径插图；索引声明截图 ID 和双语替代文字，白名单在 Rust 中嵌入 JPEG，应用不从 Markdown 加载 URL 或本地文件。
4. 新增 API 或行为变化时，核对实现、双语指南和截图。运行 `cargo test --locked -p janus-ui --lib help::`，检查导航、全文搜索、链接、双语锚点、截图匹配和 JPEG 解码，再打开原生帮助窗口确认显示。

## 索引和链接

`modules`、`sections`、`anchors` 按数组位置保持顺序。每个模块可以包含 `sections`（真实页面）和嵌套 `modules`（子目录）；至少有其一，最多八级模块，ID 在总索引内唯一。左侧导航递归呈现真实页面，例如自动化 → Lua → Lua 使用指南 / Lua API 参考。窗口导航键以 `page_id` 或 `page_id#anchor_id` 表示，例如 `lua.api#protocols`。锚点表的 `headings` 精确匹配各自 Markdown 的一条标题，不依赖翻译产生的 slug。公开 Markdown 保持相对链接，以便 GitHub 和本地编辑器可读；应用将索引中两个语言都已注册的相对文档目标转换为页面键，不扫描目录、不访问外部路径。不确定或未映射的链接不得触发应用动作。

主顶栏帮助图标和「关于与更新」帮助入口均以 `home` 打开，Lua 页 API 文档按钮以 `lua.api` 打开；共用一个独立原生帮助窗口。模块目录、全文搜索和截图均可离线使用。

## 发布 GitHub Wiki

仓库中的帮助文件是唯一内容源。使用 `python scripts/export-help-wiki.py target/wiki-export` 导出到新的空目录，然后与独立的 `janus.wiki.git` 工作目录比较。确认页面、图片、双语链接和目录无误，再用普通提交推送 Wiki 默认分支。导出工具不执行网络请求、Git 提交或推送，也不会覆写已有目录。发布后用未登录访问检查中英文页面和图片；不要用主仓库 Release 替代这一步。
