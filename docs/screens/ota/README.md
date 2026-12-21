# 固件升级

先在 BLE 页连接目标，再从工具箱打开对应升级页。SMP / MCUmgr 选择 ZIP，检查应用镜像；Goodix 选择 BIN 或唯一 BIN 的 ZIP，核对 Normal/Fast 与分区设置。

核对设备版本和固件后再启动。Goodix 单区地址框不可编辑。重启后重新连接并读回版本，不能只看上传完成。

[实现与验收](technical.md) · [页面地图](../README.md)

## 界面与操作图示

![SMP / MCUmgr OTA](../../help/images/ota.jpg)

*核对固件、协议和配置后再升级。*

![Goodix OTA](../../help/images/ota-goodix.jpg)

*Goodix 升级准备页面；不代表已经刷写。*

更多步骤、示例与排查请见[应用帮助](../../help/modules/ota.md)。
