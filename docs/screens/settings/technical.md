# 设置：实现与验收

代码入口：[storage.rs](../../../crates/janus-ui/src/pages/settings/storage.rs)、[appearance.rs](../../../crates/janus-ui/src/pages/settings/appearance.rs)。

外观预览与持久化配置分开；原生材质可用性取决于系统。存储目录切换不迁移旧文件，见 [统一存储](../../specs/33-unified-storage-and-runtime-logging.md)。

## 回归检查

检查取消选目录、保存失败、重启恢复、主题对比和不支持原生材质时的回退。

[页面用法](README.md) · [验证分层](../../guides/testing.md)
