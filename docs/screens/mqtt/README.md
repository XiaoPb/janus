# MQTT

填写 Broker、端口和客户端 ID；TLS 模式选择 PEM CA。连接后订阅精确主题，确认订阅结果，再向目标主题发布。

区分自己发布的 TX 与经 Broker 返回的 RX。验证时用隔离测试主题，不要把设备报文发往公共主题。

高级连接设置中关闭「清除会话」后，可为本次连接选择「进程内恢复」。意外掉线时，Janus 在同一进程内用相同客户端 ID 尝试一次；恢复期间该会话的状态栏显示「恢复中」，仍可主动断开。发送和订阅操作在恢复期间不可用，快捷循环发送停止，不会自动补发。选项不随连接配置保存，重启应用不会恢复 Janus 的在途消息。

在会话左栏使用「新建订阅」配置筛选器、QoS、颜色和可选别名；Broker 确认后才加入订阅列表。可随时编辑颜色和别名，不会重新订阅。点击订阅可筛选消息，点击消息工具栏上的 × 清除筛选。

接收格式支持 Plaintext、JSON、Base64、Hex、CBOR、MsgPack，只影响接收消息的预览，不改变原始字节、导出或复制。无法按所选格式解读时，预览回退到 Hex。

点击「EMQX 测试配置」仅创建一份未保存的表单草稿，填入 [EMQX 公共 Broker](https://www.emqx.com/en/mqtt/public-mqtt5-broker) 的 `broker.emqx.io:1883`、默认名称 `EmqxBroker` 和新客户端 ID。它保留当前 MQTT 版本，不会自动连接、保存或覆盖原配置。此地址使用明文通信，请勿发送敏感数据。需要测试时再点击「连接」。

连接时可选择 MQTT 3.1.1（默认）或 MQTT 5，两种版本均可使用 TCP、TLS、WS 或 WSS。WS/WSS 需要填写 Broker 的 WebSocket 路径（默认 `/mqtt`）；只填路径，不填完整 URL、查询参数或凭据。WSS 与 TLS 一样需要选择可信 PEM CA。MQTT 5 默认开启 Clean Start、会话过期为 0；可设置会话过期时间，关闭 Clean Start 时必须大于 0。需要断线后在当前进程恢复时，显式开启「进程内恢复」。选择 MQTT 5 不会自动降级，也不会在重新打开应用后自动连接或重放。

实际连上 MQTT 5 后，新建订阅可展开「订阅选项」，配置订阅标识符、No Local、Retain as Published、保留消息处理和用户属性。订阅标识符可留空；填写时须为 1–268435455。用户属性以输入顺序发送，可重复使用同一个名称。

[实现与验收](technical.md) · [页面地图](../README.md)

## 界面与操作图示

![MQTT 会话](../../help/images/mqtt.jpg)

*订阅、发布和消息预览可在同一会话进行。*

![MQTT 连接配置](../../help/images/mqtt-connect.jpg)

*设定本地测试 Broker 和 MQTT 版本；身份验证字段留空仅适用于允许匿名的测试端点。*

![MQTT 订阅设置](../../help/images/mqtt-subscribe.jpg)

*选择订阅过滤表达式、QoS、别名和颜色。*

更多步骤、示例与排查请见[应用帮助](../../help/modules/mqtt.md)。
