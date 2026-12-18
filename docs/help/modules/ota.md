# 固件升级 OTA

## 入口与操作

从工具箱打开对应升级工具，在该工具页扫描并连接 BLE 目标，再读出当前版本。SMP / MCUmgr 选 ZIP 并核对镜像；Goodix 选 BIN 或只含一个 BIN 的 ZIP，并核对 Normal/Fast 和分区模式。重启后重连并读回版本。

## 注意事项

Goodix 单区模式地址框不可编辑。保持供电与连接，不在同一设备并发发送其他指令。上传完成不代表新固件已生效。

![SMP / MCUmgr 升级页面](../images/ota.jpg)

![Goodix 升级页面](../images/ota-goodix.jpg)
