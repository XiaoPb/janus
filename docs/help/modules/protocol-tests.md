# 协议测试用例

## 范围与阅读方式

本页集中记录协议测试数据和回归用例。协议格式、配置与每种协议的 4 个常用示例见[设备协议与记录](protocols.md#typical-inputs)。下表用“协议”区分解析器，用“验证方式”区分自动化夹具、本机网络、虚拟串口和模拟 BLE。

## 混合日志验证样本

下列均为合成验证输入，不来自设备日志。试解可直接粘贴正文，设备实发的每行仍需要 LF 或 CRLF。

¹ 日期前缀正则：

```regex
^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d+\]\s*(?<payload>[+-]?\d+,.*)$
```

| 协议 | 规则 | 输入（行尾未显示） | 预期结果 |
| --- | --- | --- | --- |
| `line-delimited` | 按列，映射 `1:left,2:right` | `31,ld` | `left=31`；无 `right` 点 |
| `line-delimited` | 同上 | `NA,LD` | 保留一帧，没有数值点 |
| `line-delimited` | 同上 | `0,1e-3` | `left=0`，`right=0.001` |
| `line-delimited` | 按列，映射 `1:state:text,2:value` | `ld,-1.2e3` | 文本 `state=ld`，数值 `value=-1200` |
| `line-delimited` | 按字段名，映射 `raw:raw:3,flag:flag` | `[flag]=0, misc:9, [raw]:1,ld,3` | 按映射顺序得到 `raw_ch0=1`、`raw_ch2=3`、`flag=0`；没有 `raw_ch1`，跳过 `misc` |
| `line-delimited` | 同上 | `flag=5` | 只有 `flag=5`，不补 `raw` |
| `line-delimited` | 按列，字面标记 `DATA:`，映射 `1:left,2:right` | `[12:34] STATUS DATA: 31,ld` | 只有 `left=31`，不解析时间戳 |
| `line-delimited` | 按列，正则 `^.*? DATA[ ]+(?<payload>.*)$`，同一映射 | `[12:34] DATA 0,1e-3` | `left=0`，`right=0.001` |
| `line-delimited` | 同一正则 | `[12:34] STATUS 0,1e-3` | 无匹配，不解析整行 |
| `line-delimited` | 按列，日期前缀正则¹，映射 `2:device_time:text` | `2026-01-02 11:07:51.313] 31,2002/3/2 23:0:15,-166,54,477,0,0,0,0,9110632,ld,8760262,9356759,9364497,9947187,31` | `ch0=31`、`ch2=-166`、`ch11=8760262`；`device_time` 保留正文里的日期原文；无 `ch10` 点 |
| `line-delimited` | 按列，标记 `[HRV]`，映射留空 | `00> [00:00:43.490,339] <dbg> driver: sensor: [GH][D][HRV] 440, 338, 0, 0, 25, 2` | 仅 `ch0`–`ch5`，中间两个 0 保留 |
| `line-delimited` | 按字段名，标记 `DATA`，映射 `hrv_fi:hrv_fi,gs:gs:3,GF:GF:2,raw:raw:2` | `DATA hrv_fi=302,gs=0,ld,2,CF:0,3,GF=ld,ld,raw:101,102,` | `gs_ch0=0`、`gs_ch2=2`、`raw_ch0=101`、`raw_ch1=102`；跳过 `CF`，`gs_ch1` 和 `GF` 两槽没有点 |
| `line-delimited` | 同上，所有数值槽缺失 | `DATA hrv_fi=ld,gs=ld,ld,ld,GF=ld,ld,raw:ld,ld` | 保留一帧，所有数值通道留空 |
| `line-delimited` | 同上，下一条有效数据 | `DATA hrv_fi=303,gs=1,2,3,GF=8,ld,raw:104,105` | `GF_ch0=8`，`GF_ch1` 仍为空；其他通道维持原名和槽位 |
| `line-delimited` | 普通分隔符，COM9↔COM10，标记 `DATA ` | `INFO 900,1` → `DATA 31,ld` → `DATA NA,ld` → `DATA 0,1e-3` | 忽略 INFO；共 3 帧，中间帧全缺测；CSV 只有 `left=31`、`left=0`、`right=0.001` 三条数值记录 |
| `plain-text` | 纯文本，标记 `DATA:` | `uptime=10` → `DATA: x=ld` → `DATA: x=0` | 忽略未标记行；一帧缺测，后一帧 `x=0` |
| `wave-text` | 波形文本，标记 `DATA:` | `boot 123` → `DATA: ld,2e2,0` → `DATA: ld;MISSING` | 第一行无匹配；第二行 `CH2=200`、`CH3=0`；最后一帧全缺测 |
| `json-lines` | JSON Lines，标记 `DATA:`，指针 `/x` | `boot {"x":3}` → `DATA: {"x":0}` → `DATA: {"x":"ld"}` | 忽略未标记行；数字 `0` 入图；JSON 字符串仍不是数值 |

## 其他输入与边界用例

| 协议 | 配置或场景 | 输入 | 预期结果 |
| --- | --- | --- | --- |
| `line-delimited` | 按列，映射 `1:value` | `ld,0` → `ld,ld` → `-1.2e3,2` | 首帧只有 `ch1=0`；次帧全缺测；末帧 `value=-1200`、`ch1=2`。 |
| `line-delimited` | 按列，HRV 正则含 `payload` | `[HRV] 440,338,ld,0,25,2` → `[HRV] AlphabeticalPlaceholderLongerThanThirtyTwoCharacters,,MISSING` → `[HRV] ` | 首帧 `ch2` 留空、`ch3=0`；第二帧全缺测；第三行未匹配。 |
| `line-delimited` | 按字段名：固定槽 `raw:raw:2` | `raw=1,`；`raw=1,2,3`；`raw=1,2 raw=3,4` | 分别因槽不足、槽过多、同键重复报 `InvalidField`。 |
| `line-delimited` | 按字段名：方括号键与空格边界 | `#[ch_num]:1, [all_num]:3, [ch_id]:6, [rawdata]:344075, [ipd_pa]:3691520 [agc_info]:2621440` | 取 `#` 之后，6 个字段均可读；`ipd_pa` 与 `agc_info` 可只用空格分开。 |
| `line-delimited` | 按字段名：顺序变化、空槽、未知键 | `[raw]=ld,3.5e1 GF=4,NA gs=1,,0 hrv_fi=-7` → `[hrv_fi]:ld raw:ld,NA,` → `CF:0,3` | 首帧 `raw_ch1=35`、`GF_ch0=4`、`gs_ch0=1`、`gs_ch2=0`、`hrv_fi=-7`；次帧全缺测；最后未匹配。 |
| `line-regex` | 命名捕获，`x:x,y:label:text,z:z` | `info TAG ld,ld,9` → `info TAG 0,ld` → `unmatched` | 首帧 `z=9`，两帧都保留文本 `label=ld`；次帧 `x=0`；第三行未匹配。 |
| `wave-regex` | 两个位置捕获，全部允许字母或数字 | `junk` → `TAG ld,1` → `TAG ld,missing` → `TAG 0,2` | 忽略首行；后续依次只有 `CH2=1`、全缺测、`CH1=0` 与 `CH2=2`。 |
| `wave-text` | 整行，无标签空白分隔 | `boot ready` → `boot 123` → `ld 1 2` → `1 ld 2` → `1 NA 2` | 前三条无匹配；后两帧各有 `CH1=1`、`CH3=2`，不补 `CH2`。 |
| `plain-text` | UTF-8、CRLF 与跨包 | `温度=25.5\r\n hr = 72\nready\n` | 穷举各字节切分点，两条样本加一条文本提示均保持原顺序。 |
| `plain-text` | 非有限值、坏字段与编码错误后恢复 | `x=NaN` → `=9` → `x=inf` → 无效 UTF-8 → `x=7` | 前四条不生成样本；下一条生成 `x=7`。断流时半帧不拼到下条。 |
| `line-delimited` | 旧版列映射与别名 | `23.5,,OK,7` | 第 2 槽为空，第 3 槽可按文本映射，末列仍是 `ch3=7`。 |
| `json-lines` | 流式 JSON、换行与 JSON Pointer | JSON 每行独立；数值字段、错误行、合法后续行 | 切包不会丢帧，坏行不产生数值，后续有效 JSON 独立生效。 |
| `wave-text` | 旧有标记与数值混合语法 | `1,2,3`；`ADC=0x3FF temp = -0b101`；`1,,3`；`1,y:5` | 分别为三路、`ADC=1023` 与 `temp=-5`、`CH1=1` 与 `CH3=3`；最后的混合语法不出帧。 |
| `wave-regex` | 命名及位置捕获、全匹配模式 | `T=23.5C H=45%`；`ADC=0xFF y=-5`；`x2` → `1x3` | 前两例分别得 `T=23.5/CH2=45`、`CH1=255/CH2=-5`；最后缺首捕获也不改变 `zz`、`aa` 的顺序。 |
| `justfloat` | 同步尾标与恢复 | LE `f32(1)` → `01 02` → `NaN` → 512 个 `04` → LE `f32(-2.5)`；各段后接 `00 00 80 7F` | 第一段仅同步；错误长度、非有限量和超长段不出数值；正常末段输出 `CH1=-2.5`。 |
| `wave-binary` | 同步头 `AA 55`，布局 `>2h<xBf`；无头 `bB` | `00 AA AA 55 FF FE 00 01 02 00 00 00 80 3F`；`FF FF` | 第一例跳过前噪声与填充，结果 `[-2,1,0,1]`；第二例区分有符号 `-1` 和无符号 `255`。 |
| `gh-uprotocol` | GH3220 绝对帧、压缩帧、分片与回复 | 参考向量；切包、坏 CRC、序号跳变、绝对帧重同步（见索引） | 校验错误与帧丢失不产生伪样本；重新收到有效绝对帧后独立恢复。 |
| `gh-rpc` | GH RPC `G` 与类型化回复 | 分片、变长数、增量、NUL 字节、无符号低位（见索引） | 仅完整且类型正确的载荷生成样本；按原始字节保留二进制字段。 |
| `rpc` | 通用 RPC 封帧与恢复 | 参考向量覆盖每个切分点、坏校验、乱流和长度上限 | 保留键和不透明参数；坏帧不吞掉后续合法帧，不尝试按 GH 样本解码。 |
| `wave-text` / `justfloat` | 本机 TCP：两会话分别切包；随后重绑 | `a:2,b:3\rb:4`；`00 00 80 7F 00 00 28 42 00 00 80 7F` | 文本两帧，二进制 `CH1=42`；重绑后旧来源不可读，新来源初始无数据。 |

## 协议测试用例完整索引

以下四表共列 **255 个具名用例**，包含早期用例，一个测试函数一行。范围包括所有核心协议测试，以及协议会话、CSV 录制、配置、Lua 协议接口、协议页面和独立测试端。不是 Janus 全项目的测试总数。可用表内测试名和模块／目标定位源码，查看全部测试数据和参数组合；上面的样本为脱敏等价输入。共用层测试不绑定某一种线协议。

独立测试端逐一检查 8 种模式的数据会变化：`plain`、`delimited`、`regex`、`json-lines`、`wave-text`、`wave-regex`、`justfloat`、`wave-binary`。这不是 8 种格式都连接了实体设备。

#### 核心解析、封帧与声明: `janus-protocols` (127)

| 协议 | 测试用例 | 模块或目标 | 验证方式 |
| --- | --- | --- | --- |
| `gh-uprotocol` | `event_fifo_and_cascade_limits` | `capabilities::operations::tests` | 自动化夹具 |
| `gh-uprotocol` | `mode_and_sampling_formats_are_distinct` | `capabilities::operations::tests` | 自动化夹具 |
| `gh-uprotocol` | `operations_reject_cross_profile_and_bad_lengths` | `capabilities::operations::tests` | 自动化夹具 |
| `gh-uprotocol` | `register_wire_and_evidence` | `capabilities::operations::tests` | 自动化夹具 |
| `gh-rpc` | `call_replies_are_strict_arrays` | `capabilities::rpc_operations::tests` | 自动化夹具 |
| `gh-rpc` | `config_batch_is_one_frame_and_requires_its_own_return` | `capabilities::rpc_operations::tests` | 自动化夹具 |
| `gh-rpc` | `invalid_requests_never_encode` | `capabilities::rpc_operations::tests` | 自动化夹具 |
| `gh-rpc` | `secure_reply_is_not_ack_or_error` | `capabilities::rpc_operations::tests` | 自动化夹具 |
| `gh-uprotocol` | `opened_functions_accepts_sdk_zero_prefix_but_not_query_echo` | `capabilities::typed_command` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `typed_command_disabled_references_are_not_send_capabilities` | `capabilities::typed_command` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `typed_command_golden_queries_and_strict_returns` | `capabilities::typed_command` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `typed_command_locked_exact_legacy_endianness_and_dual_modes` | `capabilities::typed_command` | 自动化夹具 |
| `gh-uprotocol` | `typed_command_register_read_checks_echo_direction_length_and_crc` | `capabilities::typed_command` | 自动化夹具 |
| `gh-uprotocol` | `typed_command_register_table_is_bounded_by_legacy_fifty_pair_batches` | `capabilities::typed_command` | 自动化夹具 |
| `gh-rpc` | `typed_command_rpc_returns_need_final_direction_invoke_type_and_count` | `capabilities::typed_command` | 自动化夹具 |
| `plain-text` | `damaged_frames_never_yield_numbers_or_join_across_gaps` | `codec_fixtures` | 自动化夹具 |
| `plain-text` | `encoding_accepts_one_line_only` | `codec_fixtures` | 自动化夹具 |
| `plain-text` | `every_split_of_utf8_crlf_and_multiple_samples_is_equivalent` | `codec_fixtures` | 自动化夹具 |
| `plain-text` | `exact_versions_and_isolated_instances` | `codec_fixtures` | 自动化夹具 |
| `plain-text` | `malformed_preframed_input_never_injects_channels` | `codec_fixtures` | 自动化夹具 |
| `plain-text` | `overflow_discards_until_delimiter_not_just_the_prefix` | `codec_fixtures` | 自动化夹具 |
| `plain-text` | `preframed_and_streamed_samples_agree_without_losing_channel_identity` | `codec_fixtures` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `editable_function_masks_can_only_come_from_the_semantic_catalog` | `command_schema::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `every_catalog_command_has_a_builtin_row_and_all_controls_are_declared` | `command_schema::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `layout_load_does_not_grant_missing_or_unverified_capabilities` | `command_schema::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `version_limits_and_yaml_features_are_checked_before_loading` | `command_schema::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `every_wire_bit_is_selectable_or_preserved_as_unknown` | `function_mask::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `named_masks_are_protocol_specific` | `function_mask::tests` | 自动化夹具 |
| `gh-rpc` | `binary_keys_and_noncanonical_array_keys_remain_lossless` | `gh_rpc::tests` | 自动化夹具 |
| `gh-rpc` | `groups` | `gh_rpc::tests` | 自动化夹具 |
| `gh-rpc` | `indexed_chain_wraps_but_is_bounded` | `gh_rpc::tests` | 自动化夹具 |
| `gh-rpc` | `legacy_fixtures` | `gh_rpc::tests` | 自动化夹具 |
| `gh-rpc` | `orphan_tail_blocked_across_chunks` | `gh_rpc::tests` | 自动化夹具 |
| `gh-rpc` | `poisoned_routes_bounded_and_reset` | `gh_rpc::tests` | 自动化夹具 |
| `gh-rpc` | `sample_delta_keeps_unsigned_low_word_and_unknown_id` | `gh_rpc::tests` | 自动化夹具 |
| `gh-rpc` | `typed_wire_vectors_preserve_nul_and_binary_arrays` | `gh_rpc::tests` | 自动化夹具 |
| `gh-rpc` | `validation` | `gh_rpc::tests` | 自动化夹具 |
| `gh-uprotocol` | `header_bits` | `gh3220::data::tests` | 自动化夹具 |
| `gh-uprotocol` | `plain_record` | `gh3220::data::tests` | 自动化夹具 |
| `gh-uprotocol` | `decode_doc_example` | `gh3220::data::zip::tests` | 自动化夹具 |
| `gh-uprotocol` | `decode_negative_delta` | `gh3220::data::zip::tests` | 自动化夹具 |
| `gh-uprotocol` | `decode_with_tags` | `gh3220::data::zip::tests` | 自动化夹具 |
| `gh-uprotocol` | `labels_require_exact_function_and_index_and_never_imply_units` | `gh3220::labels` | 自动化夹具 |
| `gh-uprotocol` | `all_declared_groups_keep_sparse_ordinals_and_omit_unreported_fields` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `alternate_absolute_delta_packets_reseed_without_changing_layout` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `compressed_agc_padding_and_invalid_layout` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `delta_wrap_loss_crc_and_reseed` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `loss_on_one_function_does_not_poison_another_baseline` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `mixed_envelopes_preserve_error_order` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `plain_reference_field_order_and_splits` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `plotted_channels_exclude_identifiers_and_register_words` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `soft_agc_flag_is_only_metadata_for_compressed_non_ecg` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `splice_sequence_recovery_and_signed_result` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `strict_lengths_fifo_and_event_no_ack` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `zipped_ambient_is_absolute_and_agc_delta_is_not_raw` | `gh3220::samples` | 自动化夹具 |
| `gh-uprotocol` | `adapter_keeps_distinct_runtime_and_monitor_limits` | `gh3220::tests` | 自动化夹具 |
| `gh-uprotocol` | `adapter_queries_match_pre_vendor_bytes_and_reject_other_shapes` | `gh3220::tests` | 自动化夹具 |
| `gh-uprotocol` | `all_splits_and_coalescing` | `gh3220::tests` | 自动化夹具 |
| `gh-uprotocol` | `crc_failure_rescans_embedded_reply_without_rewriting_bytes` | `gh3220::tests` | 自动化夹具 |
| `gh-uprotocol` | `explicit_read_is_not_a_reply` | `gh3220::tests` | 自动化夹具 |
| `gh-uprotocol` | `noise_bad_length_crc_and_back_to_back_traffic` | `gh3220::tests` | 自动化夹具 |
| `json-lines` | `fragmented_json_and_recovery` | `json_lines::tests` | 自动化夹具 |
| `json-lines` | `validate_mapping_and_commands` | `json_lines::tests` | 自动化夹具 |
| `line-delimited` | `aliases_and_automatic_names_never_share_a_channel` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` | `automatic_projection_bounds_entire_rows` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` / `line-regex` | `byte_splits_and_empty_columns` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` / `line-regex` | `configuration_bounds` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` | `delimited_aliases_overlay_numeric_columns` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` | `delimited_metadata_preserves_physical_order_without_changing_raw_events` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` / `line-regex` | `dense_rows_stop_atomically_and_recover` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` / `line-regex` | `malformed_fields_do_not_shift_or_drop_siblings` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` / `line-regex` | `name_and_total_schema_bytes_are_bounded_before_trimming` | `line_rules::tests` | 自动化夹具 |
| `line-regex` | `named_and_indexed_only_first_match` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` | `ordered_schema_keeps_late_and_aliased_columns` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` / `line-regex` | `projected_text_bytes_checked_before_copying` | `line_rules::tests` | 自动化夹具 |
| `line-delimited` / `line-regex` | `recover_overflow_utf8_and_eof` | `line_rules::tests` | 自动化夹具 |
| Goodix OTA / SMP/MCUmgr OTA | `both_drivers_cancel_before_send_and_after_first_ack` | `ota::tests` | 自动化夹具 |
| Goodix OTA | `goodix_legacy_whole_file_size_and_signed_marker_supported` | `ota::tests` | 自动化夹具 |
| Goodix OTA | `goodix_normal_wire_vector_and_address_overflow` | `ota::tests` | 自动化夹具 |
| Goodix OTA | `goodix_rejected_end_never_reports_completion` | `ota::tests` | 自动化夹具 |
| Goodix OTA / SMP/MCUmgr OTA | `invalid_offsets_failure_codes_and_mismatched_hash_rejected` | `ota::tests` | 自动化夹具 |
| SMP/MCUmgr OTA | `mcuboot_tlv_digest_covers_header_payload_and_protected_fields` | `ota::tests` | 自动化夹具 |
| Goodix OTA / SMP/MCUmgr OTA | `timeout_corruption_and_wrong_ack_never_advance_or_retry` | `ota::tests` | 自动化夹具 |
| SMP/MCUmgr OTA | `unsigned_mcuboot_structural_inspection_is_not_authentication` | `ota::tests` | 自动化夹具 |
| `plain-text` | `a_line_split_across_packets_is_delivered_once` | `plain_text::tests` | 自动化夹具 |
| `plain-text` | `complete_lines_are_split_on_lf` | `plain_text::tests` | 自动化夹具 |
| `plain-text` | `crlf_is_normalised_to_a_single_break` | `plain_text::tests` | 自动化夹具 |
| `plain-text` | `encode_appends_a_newline_only_when_missing` | `plain_text::tests` | 自动化夹具 |
| `plain-text` | `flush_returns_the_trailing_partial_line` | `plain_text::tests` | 自动化夹具 |
| `plain-text` | `non_utf8_bytes_are_replaced_instead_of_panicking` | `plain_text::tests` | 自动化夹具 |
| `plain-text` | `oversized_lines_are_emitted_and_counted_as_dropped` | `plain_text::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `attachments_preserve_interleaved_columns` | `profile::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `profile_legacy_repack_preserves_zero_and_high_timestamp` | `profile::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `project_rows_no_fabricated_time_or_zero` | `profile::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `reject_yaml_expansion_and_authority_changes` | `profile::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `typed_command_query_and_allowlist` | `profile::tests` | 自动化夹具 |
| `gh-rpc` | `typed_command_rpc_requires_secure_return_not_request` | `profile::tests` | 自动化夹具 |
| `rpc` | `builder_defaults_and_wire_limits` | `rpc_frames` | 自动化夹具 |
| `rpc` | `checksum_and_layout_errors_recover_without_swallowing_next_header` | `rpc_frames` | 自动化夹具 |
| `rpc` | `independent_streams_and_gaps` | `rpc_frames` | 自动化夹具 |
| `rpc` | `legacy_vectors_at_every_split` | `rpc_frames` | 自动化夹具 |
| `line-delimited` | `malformed_selectors_and_named_schema_do_not_open_and_token_scans_are_bounded` | `session::mixed_log_tests` | 自动化夹具 |
| `line-delimited` | `mapped_missing_sample_is_not_a_global_error_or_a_dropped_frame` | `session::mixed_log_tests` | 自动化夹具 |
| `line-delimited` | `named_fields_skip_unknown_and_keep_stable_tuple_positions` | `session::mixed_log_tests` | 自动化夹具 |
| `line-delimited` | `prefixed_columns_keep_original_physical_positions` | `session::mixed_log_tests` | 自动化夹具 |
| `line-regex` / `wave-regex` / `wave-text` | `regex_missing_is_sparse_and_explicit_text_is_not_filtered` | `session::mixed_log_tests` | 自动化夹具 |
| `plain-text` / `wave-text` / `json-lines` （解析）; `wave-binary` / `justfloat` / `gh-uprotocol` / `gh-rpc` / `rpc` （拒绝） | `selected_codec_grammars_remain_distinct_and_binary_rules_rejected` | `session::mixed_log_tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` / `rpc` | `binary_commands_preserve_identity_and_partial_state` | `session::structured_tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` / `rpc` | `binary_faults_are_ordered_and_do_not_hide_next_frame` | `session::structured_tests` | 自动化夹具 |
| 共用层（无单一协议） | `exact_config_and_version` | `session::structured_tests` | 自动化夹具 |
| `gh-uprotocol` | `gh_function_info_is_not_a_reply_or_sample` | `session::structured_tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `gh_samples_keep_function_order_sparse_channels_and_missing_values` | `session::structured_tests` | 自动化夹具 |
| `line-delimited` | `line_budget_spans_all_internal_chunks` | `session::structured_tests` | 自动化夹具 |
| 共用层（无单一协议） | `previews_cannot_cross_protocols` | `session::structured_tests` | 自动化夹具 |
| `line-delimited` | `rows_retain_mixed_fields_and_do_not_cross_streams` | `session::structured_tests` | 自动化夹具 |
| `line-delimited` | `streaming_chunks_preserve_all_rows` | `session::structured_tests` | 自动化夹具 |
| 共用层（无单一协议） | `bindings_never_share_partial_bytes_or_paths` | `session::tests` | 自动化夹具 |
| `rpc` / `gh-rpc` | `exact_identity_and_typed_rpc` | `session::tests` | 自动化夹具 |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `all_forms_open_registered_decoders` | `simple_schema::tests` | 自动化夹具 |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `rejects_changes_to_closed_contract` | `simple_schema::tests` | 自动化夹具 |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `strict_drafts_and_one_based_columns` | `simple_schema::tests` | 自动化夹具 |
| `wave-text` | `channel_budget_is_per_session_and_does_not_renumber` | `waveform::tests` | 自动化夹具 |
| `justfloat` | `float_sync_drops_first_segment_and_recovers` | `waveform::tests` | 自动化夹具 |
| `wave-binary` | `packed_layouts` | `waveform::tests` | 自动化夹具 |
| `wave-regex` | `regex_modes` | `waveform::tests` | 自动化夹具 |
| `wave-regex` / `justfloat` / `wave-binary` | `source_order_of_optional_wave_regex_and_numbered_formats` | `waveform::tests` | 自动化夹具 |
| `wave-text` | `text_styles_reject_mixed_or_diagnostic_lines` | `waveform::tests` | 自动化夹具 |

#### 设备会话、CSV 与持久化: `janus-services` (69)

| 协议 | 测试用例 | 模块或目标 | 验证方式 |
| --- | --- | --- | --- |
| `gh-uprotocol` | `gh_function_info_stays_out_of_rows_and_clears_with_binding` | `app_service::protocol::tests` | 自动化夹具 |
| `gh-uprotocol` | `gh3220_uses_custom_v2_csv_source_keys_not_header_labels` | `app_service::protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `live_snapshot_fields_follow_dynamic_arrival_not_spelling` | `app_service::protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `protocol_history_evicts_old_rows_without_counting_parser_errors` | `app_service::protocol::tests` | 自动化夹具 |
| `gh-rpc` | `rpc_live_order_matches_recorded_csv_and_handles_late_fields` | `app_service::protocol::tests` | 自动化夹具 |
| `line-delimited` | `sparse_delimited_fields_follow_binding_column_order` | `app_service::protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `text_bytes_can_evict_history_long_before_the_record_limit` | `app_service::protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `protocol_revision_is_atomic_per_device_and_preserves_raw_packets` | `app_service::serial_tests` | 自动化夹具 |
| `plain-text` | `protocol_uses_selected_service_even_for_identical_characteristic_uuids` | `ble_protocol_paths` | 模拟 BLE（`ble-native`） |
| `gh-uprotocol` | `gh3220_pair` | `gh3220_uart` | 虚拟串口验收（本轮未重跑） |
| `gh-uprotocol` | `gh3220_peer` | `gh3220_uart` | 交互测试端（不计默认通过） |
| `gh-uprotocol` | `sdk_vector` | `gh3220_uart` | 自动化夹具 |
| `gh-rpc` | `ghrpc_pair` | `ghrpc_uart` | 虚拟串口验收（本轮未重跑） |
| `gh-rpc` | `ghrpc_peer` | `ghrpc_uart` | 交互测试端（不计默认通过） |
| `gh-rpc` | `independent_version` | `ghrpc_uart` | 自动化夹具 |
| 共用层（无单一协议） | `caller_timeout_quarantines_a_late_wire_reply` | `lua_protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `cancelling_an_outstanding_query_rejects_a_late_same_kind_response` | `lua_protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `current_uses_bound_mapping_then_configure_uses_a_private_decoder` | `lua_protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `declared_commands_reference_real_executable_capabilities` | `lua_protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `every_descriptor_opens_and_line_rules_remain_local` | `lua_protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `external_script_handles_are_session_local_and_gh_queries_require_a_match` | `lua_protocol::tests` | 自动化夹具 |
| 共用层（无单一协议） | `repeated_live_bind_keeps_pending_frames_but_rotating_binding_does_not` | `lua_protocol::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `cannot_publish_another_name_or_wrap_at_segment_limit` | `protocol_csv::naming::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `concurrent_writers_claim_unique_segments` | `protocol_csv::naming::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `device_names_preserve_labels_hide_ids_and_share_collision_sequence` | `protocol_csv::naming::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `late_collision_retains_both_files` | `protocol_csv::naming::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `reserved_names_paths_and_addresses_rejected_before_io` | `protocol_csv::naming::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `stable_name_and_no_reuse_of_published_or_stale_files` | `protocol_csv::naming::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `utc_boundary_dates` | `protocol_csv::naming::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `absolute_delta_and_fragment_flags_do_not_change_layout` | `protocol_csv::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `file_in_place_of_root_reports_failure_without_publish` | `protocol_csv::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `function_directory_must_not_be_a_link` | `protocol_csv::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `late_collision_is_publication_failure_not_an_invented_gap` | `protocol_csv::tests` | 自动化夹具 |
| `gh-rpc` | `rpc_integer_round_trip_layout_and_crash_tail_salvage` | `protocol_csv::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `saturated_channel_closes_at_first_gap_and_never_blocks` | `protocol_csv::tests` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `settings_and_function_directories_are_lazy` | `protocol_csv::tests` | 自动化夹具 |
| `plain-text` （模拟） | `no_id_commands_require_preview_confirmation_and_timeout_resync` | `protocol_mock` | 自动化夹具 |
| `plain-text` （模拟） | `plot_consumes_only_current_route_and_revision` | `protocol_mock` | 自动化夹具 |
| `plain-text` （模拟） | `protocol_revision_and_route` | `protocol_mock` | 自动化夹具 |
| 共用层（无单一协议） | `corrupt_unknown_duplicate_or_busy_files_are_not_overwritten` | `protocol_profiles::tests` | 自动化夹具 |
| `line-delimited` | `delimited_profiles_preserve_empty_and_explicit_mappings` | `protocol_profiles::tests` | 自动化夹具 |
| `line-delimited` | `named_drafts_round_trip_and_replace_without_live_state` | `protocol_profiles::tests` | 自动化夹具 |
| 共用层（无单一协议） | `new_catalog_copies_legacy_on_first_save_and_never_overwrites_it` | `protocol_profiles::tests` | 自动化夹具 |
| `line-delimited` / `json-lines` | `prefixed_named_and_json_profiles_round_trip_without_changing_existing_profiles` | `protocol_profiles::tests` | 自动化夹具 |
| `line-regex` | `named_regex_keeps_the_same_row_and_rejects_invalid_configuration` | `protocol_service` | 自动化夹具 |
| `line-delimited` | `named_vectors_live_tcp_preserve_holes_and_csv_records_only_values` | `protocol_service` | 本机 TCP |
| `line-delimited` | `numeric_placeholders_keep_the_whole_sample_cursor_without_zero_filling` | `protocol_service` | 自动化夹具 |
| `line-delimited` | `prefixed_delimited_preview_retains_columns_and_does_not_guess_from_info` | `protocol_service` | 自动化夹具 |
| `line-delimited` | `preview_uses_complete_records_and_discloses_cursor_gaps` | `protocol_service` | 自动化夹具 |
| `line-delimited` / `gh-uprotocol` | `tcp_commands_and_two_bindings_are_isolated` | `protocol_service` | 本机 TCP |
| `gh-uprotocol` / `gh-rpc` | `active_binding_allows_external_stop_and_tracks_only_acknowledged_masks` | `protocol_transaction` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `automation_and_protocol_transactions_exclude_each_other_before_submission` | `protocol_transaction` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `disconnect_retires_pending_and_legacy_rpc_preview_cannot_bypass_typed_path` | `protocol_transaction` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `function_selection_uses_the_current_protocol_and_never_writes` | `protocol_transaction` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `local_disconnect_cancels_at_request_time_not_delayed_close_time` | `protocol_transaction` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `local_disconnect_preserves_only_timely_queued_acknowledgements` | `protocol_transaction` | 自动化夹具 |
| `gh-rpc` | `mcp_fixed_link_status_dispatch_emits_exactly_one_known_read_only_call` | `protocol_transaction` | 自动化夹具 |
| `gh-rpc` | `mcp_fixed_link_status_does_not_admit_actual_tcp_or_forged_uart_identity` | `protocol_transaction` | 自动化夹具 |
| `gh-rpc` | `mcp_fixed_link_status_receipt_expires_and_matches_every_identity_part` | `protocol_transaction` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `mode_ack_replaces_registration_and_clears_opened_functions_only_on_success` | `protocol_transaction` | 自动化夹具 |
| `gh-rpc` | `rpc_config_reserves_completion_and_quarantines_an_interrupted_begin` | `protocol_transaction` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `timeout_then_late_reply_quarantines_even_after_rebind` | `protocol_transaction` | 自动化夹具 |
| `gh-uprotocol` / `gh-rpc` | `tx_and_notifications_are_not_ack_and_invalid_previews_never_transmit` | `protocol_transaction` | 自动化夹具 |
| `line-delimited` | `mixed_log_pair` | `simple_uart` | COM9↔COM10 虚拟串口（此前实测） |
| `line-delimited` / `line-regex` | `saved_drafts_roundtrip_with_exact_aliases` | `simple_uart` | 自动化夹具 |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` | `simple_pair` | `simple_uart` | 虚拟串口验收（本轮未重跑） |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` | `simple_ui_peer` | `simple_uart` | 交互测试端（不计默认通过） |
| `wave-text` / `justfloat` | `waveform_tcp_binding_isolation_and_rebind` | `waveform` | 本机 TCP |
| `wave-text` | `waveform_txt_requires_regular_utf8_and_accepts_final_line` | `waveform` | 自动化夹具 |

#### 界面、侧栏与试解: `janus-ui` (52)

| 协议 | 测试用例 | 模块或目标 | 验证方式 |
| --- | --- | --- | --- |
| 共用层（无单一协议） | `bound_scene_uses_mock_sources_not_example_data` | `parity::tests` | 界面回归 |
| 共用层（无单一协议） | `diagnostic_source_is_only_a_unique_uart_rx_binding` | `parity::tests` | 界面回归 |
| 共用层（无单一协议） | `exact_protocol_scene_routes` | `parity::tests` | 界面回归 |
| 共用层（无单一协议） | `fixture_expectations_do_not_mutate_real_catalog` | `parity::tests` | 界面回归 |
| 共用层（无单一协议） | `raw_history_keeps_device_time_and_decode_result_in_separate_columns` | `parity::tests` | 界面回归 |
| 共用层（无单一协议） | `raw_status_uses_applied_metadata_not_the_fixture` | `parity::tests` | 界面回归 |
| 共用层（无单一协议） | `sample_validation_skips_invalid_rows_and_recovers_after_lf` | `parity::tests` | 界面回归 |
| `line-delimited` | `mixed_log_editor_round_trips_mode_prefix_and_mapping` | `profile::tests` | 界面回归 |
| 共用层（无单一协议） | `profiles_round_trip_without_changing_field_types_or_order` | `profile::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `lists_are_atomic_and_bounded` | `schema_form::device_form::tests` | 界面回归 |
| `gh-uprotocol` | `factory_reads_are_little_endian_and_session_scoped` | `schema_form::factory_form::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `multiple_drafts_clear_independently_and_revoke_preview` | `schema_form::function_picker::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `readback_uses_protocol_specific_names_and_only_unknown_count` | `schema_form::function_picker::tests` | 界面回归 |
| `gh-uprotocol` | `catalog_keeps_shared_opcodes_but_not_composite_workflows` | `schema_form::local_readout::tests` | 界面回归 |
| `gh-uprotocol` | `only_passive_readouts_and_only_on_gh3220` | `schema_form::local_readout::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `register_rows_require_explicit_service_gate_and_profile` | `schema_form::register_form::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `register_values_are_hex_counts_are_decimal` | `schema_form::register_form::tests` | 界面回归 |
| `gh-rpc` | `empty_date_tracks_now_and_custom_date_does_not` | `schema_form::rpc_clock::tests` | 界面回归 |
| `gh-rpc` | `selected_clock_rejects_dst_gap_and_fold_and_keeps_explicit_offset` | `schema_form::rpc_clock::tests` | 界面回归 |
| `gh-rpc` | `rpc_pairs_only_no_cross_profile_reuse` | `schema_form::rpc_form::tests` | 界面回归 |
| `gh-rpc` | `rpc_returns_are_typed` | `schema_form::rpc_form::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `start_uses_slot_bits_stop_uses_its_own_selection` | `schema_form::sampling_form::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `choices_and_page_switches_scope_preview_to_one_device` | `schema_form::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `empty_options_leave_a_disabled_field_with_no_executable_value` | `schema_form::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `only_registered_gh_queries_dispatch_directly` | `schema_form::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `output_schema_requires_exact_bounds_and_safe_text` | `schema_form::tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `readout_requires_matching_request_command_and_argument` | `schema_form::tests` | 界面回归 |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `only_numeric_protocols_offer_the_waveform_shortcut` | `sidebar::tests` | 界面回归 |
| 共用层（无单一协议） | `sidebar_binding_is_scoped_and_rejects_stale_or_invalid_requests` | `sidebar::tests` | 界面回归 |
| `line-delimited` | `sidebar_mixed_log_requests_validate_payload_rules_before_rebind` | `sidebar::tests` | 界面回归 |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `defaults_preview_all_registered_forms` | `simple::tests` | 界面回归 |
| `json-lines` | `pointer_and_channel_are_applied` | `simple::tests` | 界面回归 |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `preview_notice_follows_locale_without_translating_data` | `simple::tests` | 界面回归 |
| 共用层（无单一协议） | `binding_callback_starts_lazy_recording_and_tracks_only_live_paths` | `tests` | 界面回归 |
| 共用层（无单一协议） | `capture_actions_explain_failures_before_the_worker_starts` | `tests` | 界面回归 |
| 共用层（无单一协议） | `capture_path_stays_locked_until_drain_finishes` | `tests` | 界面回归 |
| `line-delimited` | `column_numbers_start_at_one_and_preserve_empty_cells` | `tests` | 界面回归 |
| 共用层（无单一协议） | `csv_permission_error_suggests_changing_folder_without_exposing_raw_details` | `tests` | 界面回归 |
| 共用层（无单一协议） | `escapes_preserve_literal_bytes_and_utf8` | `tests` | 界面回归 |
| 共用层（无单一协议） | `fresh_binding_selects_all_declared_functions_and_reopen_preserves_subset` | `tests` | 界面回归 |
| `line-delimited` | `mixed_log_preview_matches_the_configured_parser_and_preserves_column_positions` | `tests` | 界面回归 |
| `line-delimited` | `named_vector_preview_preserves_field_order_and_skips_only_missing_slots` | `tests` | 界面回归 |
| 共用层（无单一协议） | `only_protocol_presentation_is_localized` | `tests` | 界面回归 |
| 共用层（无单一协议） | `portable_binding_saves_beside_the_executable` | `tests` | 按需界面验收（本轮未重跑） |
| `json-lines` | `prefixed_json_preview_keeps_literal_escape_sequences` | `tests` | 界面回归 |
| 共用层（无单一协议） | `protocol_footer_uses_live_counts_and_omits_empty_diagnostics` | `tests` | 界面回归 |
| 共用层（无单一协议） | `protocol_revision_and_route` | `tests` | 界面回归 |
| 共用层（无单一协议） | `protocol_tab_caption_follows_locale_without_rebinding` | `tests` | 界面回归 |
| `line-regex` | `regexp_supports_names_and_numeric_captures` | `tests` | 界面回归 |
| 共用层（无单一协议） | `reuse_requires_exact_route_epoch_and_binding` | `tests` | 界面回归 |
| 共用层（无单一协议） | `successful_rebind_updates_one_tab_without_inheriting_device_drafts` | `tests` | 界面回归 |
| `gh-uprotocol` / `gh-rpc` | `typed_history_is_bounded_and_does_not_mix_tx` | `tests` | 界面回归 |

#### 独立测试服务: `tests/test_protocol_server.py` (7)

| 协议 | 测试用例 | 模块或目标 | 验证方式 |
| --- | --- | --- | --- |
| 自动化测试端（非解析协议） | `test_automation_local_tcp` | `test_protocol_server.py` | 本机 TCP |
| 自动化测试端（非解析协议） | `test_automation_responses_and_tick` | `test_protocol_server.py` | 独立测试端 |
| `plain-text` / `line-delimited` / `line-regex` / `json-lines` / `wave-text` / `wave-regex` / `justfloat` / `wave-binary` | `test_default_waveforms_move_and_resync` | `test_protocol_server.py` | 独立测试端 |
| `gh-uprotocol` / `gh-rpc` | `test_gh_streams_start_and_stop` | `test_protocol_server.py` | 独立测试端 |
| `gh-uprotocol` | `test_gh3220_fragmented_registers_and_isolation` | `test_protocol_server.py` | 独立测试端 |
| `gh-rpc` | `test_ghrpc_fragmented_version_and_wrong_checksum` | `test_protocol_server.py` | 独立测试端 |
| 自动化测试端（非解析协议） | `test_serial_style_fragmented_reads` | `test_protocol_server.py` | 独立测试端 |



### 原生帧流式测试样本

以下为合成 TCP 回环测试各阶段；配置见[设备协议与记录](protocols.md#native-frame)。各阶段按顺序仅发送一次以保留绑定状态。分包前半段不产出记录；错误帧清空差分状态。

| 协议 | 分帧 | 阶段 | 输入 HEX | 预期 |
| --- | --- | --- | --- | --- |
| `native-frame` | COBS | seed | `0A 82 A2 61 78 02 A2 61 79 05 00` | x=2, y=5, scaled=2 |
| `native-frame` | COBS | split_head | `0B 82 A2 61 78 CC` | 无记录 |
| `native-frame` | COBS | split_tail | `C0 A2 61 79 04 00` | x=192, y=4, scaled=97, dx=190, dy=-1 |
| `native-frame` | COBS | missing | `0A 82 A2 61 78 C0 A2 61 79 08 00` | y=8, dy=4 |
| `native-frame` | COBS | recover_missing | `0A 82 A2 61 78 02 A2 61 79 05 00` | x=2, y=5, scaled=2, dy=-3 |
| `native-frame` | COBS | malformed | `05 01 00` | InvalidFrame |
| `native-frame` | COBS | recover_error | `0A 82 A2 61 78 08 A2 61 79 09 00` | x=8, y=9, scaled=5 |
| `native-frame` | COBS | advance | `0A 82 A2 61 78 0C A2 61 79 0B 00` | x=12, y=11, scaled=7, dx=4, dy=2 |
| `native-frame` | SLIP | seed | `01 02 00 02 02 02 00 05 C0` | x=2, y=5, scaled=2 |
| `native-frame` | SLIP | split_head | `01 02 00 DB` | 无记录 |
| `native-frame` | SLIP | split_tail | `DC 02 02 00 04 C0` | x=192, y=4, scaled=97, dx=190, dy=-1 |
| `native-frame` | SLIP | missing | `02 02 00 08 C0` | y=8, dy=4 |
| `native-frame` | SLIP | recover_missing | `01 02 00 02 02 02 00 05 C0` | x=2, y=5, scaled=2, dy=-3 |
| `native-frame` | SLIP | malformed | `01 02 DB 01 C0` | InvalidFrame |
| `native-frame` | SLIP | recover_error | `01 02 00 08 02 02 00 09 C0` | x=8, y=9, scaled=5 |
| `native-frame` | SLIP | advance | `01 02 00 0C 02 02 00 0B C0` | x=12, y=11, scaled=7, dx=4, dy=2 |

## Modbus 只读事务测试

下列新增 27 项属于主动只读事务，不是被动解析器。各源码测试函数包含全部参数组合。虚拟串口用例必须单独启用，不代表物理 RS485 时序验证；软件串口同样不代表物理层认证。离屏界面使用实际本机 TCP 对端，不是桌面鼠标操作。

| 协议 | 测试用例 | 模块或目标 | 验证方式 |
| --- | --- | --- | --- |
| Modbus RTU/TCP | `request_wire_and_limits` | `janus-protocols / modbus_read` | 编解码夹具 |
| Modbus RTU/TCP | `tcp_fragmented_stale_and_exact_words` | `janus-protocols / modbus_read` | 编解码夹具 |
| Modbus RTU/TCP | `tcp_header_and_matching_validation` | `janus-protocols / modbus_read` | 编解码夹具 |
| Modbus RTU/TCP | `rtu_fragmentation_errors_and_exception` | `janus-protocols / modbus_read` | 编解码夹具 |
| Modbus RTU/TCP | `bit_padding_and_maximal_reply` | `janus-protocols / modbus_read` | 编解码夹具 |
| Modbus RTU/TCP | `tcp_stale_validation_and_trailing_frames` | `janus-protocols / modbus_read` | 编解码夹具 |
| Modbus RTU/TCP | `tcp_future_or_zero_tid_fails_closed_even_with_current_reply` | `janus-protocols / modbus_read` | 编解码夹具 |
| Modbus RTU/TCP | `exact_epoch_ack_and_fragmented_reply_cannot_be_forged_by_stale_events` | `janus-services / protocol::modbus` | 类型化事件及模拟时钟 |
| Modbus RTU/TCP | `deadline_is_visible_without_tick_and_failure_keeps_claim` | `janus-services / protocol::modbus` | 类型化事件及模拟时钟 |
| Modbus RTU/TCP | `unsubmitted_enqueue_failure_releases_only_new_claim_and_consumes_tid` | `janus-services / protocol::modbus` | 类型化事件及模拟时钟 |
| Modbus RTU/TCP | `rtu_guard_uses_open_and_idle_rx_time_and_rejects_pre_ack_rx` | `janus-services / protocol::modbus` | 类型化事件及模拟时钟 |
| Modbus RTU/TCP | `delayed_pre_admission_rx_invalidates_rtu_silence` | `janus-services / protocol::modbus` | 类型化事件及模拟时钟 |
| Modbus RTU/TCP | `exception_is_healthy_but_malformed_or_unexpected_idle_bytes_taint` | `janus-services / protocol::modbus` | 类型化事件及模拟时钟 |
| Modbus RTU/TCP | `transaction_id_exhaustion_does_not_wrap_or_admit_stale_session` | `janus-services / protocol::modbus` | 类型化事件及模拟时钟 |
| Modbus RTU/TCP | `local_disconnect_accepts_only_prior_packet_timestamps` | `janus-services / protocol::modbus` | 类型化事件及模拟时钟 |
| Modbus RTU/TCP | `rtu_service_claim_and_crc_with_software_byte_stream` | `janus-services / modbus_read` | 软件串口字节流 |
| Modbus RTU/TCP | `rtu_frame_gap_uses_confirmed_framing_and_high_speed_floor` | `janus-services / modbus_read` | 软件夹具 |
| Modbus RTU/TCP | `real_tcp_read_claim_matches_exact_tid_and_blocks_only_that_session` | `janus-services / modbus_read integration` | 本机 TCP |
| Modbus RTU/TCP | `timeout_stale_epoch_and_previous_unconfirmed_raw_write_fail_closed` | `janus-services / modbus_read integration` | 本机 TCP |
| Modbus RTU/TCP | `non_tcp_listener_peers_and_udp_are_not_modbus_targets` | `janus-services / modbus_read integration` | 本机 TCP |
| Modbus RTU/TCP | `rtu_virtual_com9_com10_read_and_release` | `janus-services / modbus_read integration` | Windows 虚拟串口（单独启用） |
| Modbus RTU/TCP | `future_or_zero_tid_requires_reconnect_without_matched_reply` | `janus-services / modbus_read integration` | 本机 TCP |
| Modbus RTU/TCP | `protocol_pristine_requires_no_write_admission_even_after_failure` | `janus-transports / session` | L0 夹具 |
| Modbus RTU/TCP | `modbus_draft_uses_decimal_zero_based_address_and_protocol_limits` | `janus-ui / protocols::modbus` | 界面夹具 |
| Modbus RTU/TCP | `modbus_results_are_unsigned_exact_rows_and_paginate_without_loss` | `janus-ui / protocols::modbus` | 界面夹具 |
| Modbus RTU/TCP | `known_modbus_error_details_are_localized_without_raw_diagnostics` | `janus-ui / protocols::modbus` | 界面夹具 |
| Modbus RTU/TCP | `modbus_live_library_reads_and_releases_real_tcp_peer` | `janus-ui / protocols::modbus` | 离屏 GPUI + 本机 TCP |

## Modbus 写主站与模拟从站测试

下列新增 25 项具名用例覆盖写帧、一次性预览及实际入队截止、变更控制失效、独立本机模拟器。此前实际 GPUI TCP 夹具也扩展了预览不发送、明确确认、精确回显及模拟器启停。虚拟串口单独启用，未对实际硬件执行写入。

| 协议 | 测试用例 | 模块或目标 | 验证方式 |
| --- | --- | --- | --- |
| Modbus RTU/TCP | `exact_ack_rejects_mismatch_and_noise` | `janus-protocols / modbus_write` | 编解码夹具 |
| Modbus RTU/TCP | `exact_requests_and_ack_all_functions` | `janus-protocols / modbus_write` | 编解码夹具 |
| Modbus RTU/TCP | `limits_and_no_address_wrap` | `janus-protocols / modbus_write` | 编解码夹具 |
| Modbus RTU/TCP | `stale_write_ack_shapes_checked` | `janus-protocols / modbus_write` | 编解码夹具 |
| Modbus RTU/TCP | `multiple_write_ack_validates_quantity_not_payload` | `janus-services / protocol::modbus` | 类型化事件及模拟时钟 |
| Modbus RTU/TCP | `write_ack_requires_exact_session_ack_and_echo_in_both_modes` | `janus-services / protocol::modbus` | 类型化事件及模拟时钟 |
| Modbus RTU/TCP | `write_tid_exhaustion_does_not_wrap_after_successful_read` | `janus-services / protocol::modbus` | 类型化事件及模拟时钟 |
| Modbus RTU/TCP | `write_timeout_and_disconnect_never_admit_late_ack` | `janus-services / protocol::modbus` | 类型化事件及模拟时钟 |
| Modbus RTU/TCP | `write_wrong_echo_or_pre_ack_reply_is_uncertain_and_never_retries` | `janus-services / protocol::modbus` | 类型化事件及模拟时钟 |
| Modbus RTU/TCP | `admitted_control_invalidates_only_exact_mutating_preview` | `janus-services / modbus_read` | 软件确认票据夹具 |
| Modbus RTU/TCP | `expiry_crossing_admission_or_frame_prepare_never_queues_write` | `janus-services / modbus_read` | 软件确认票据夹具 |
| Modbus RTU/TCP | `preview_expiry_exact_boundary_consumes_ticket_without_wire` | `janus-services / modbus_read` | 软件确认票据夹具 |
| Modbus TCP simulator | `all_four_reads_local_edits_fragmented_mbap_and_read_only_default` | `janus-services / modbus_simulator` | 本机 TCP 模拟器 |
| Modbus TCP simulator | `allowed_writes_exact_echo_and_atomic_validation` | `janus-services / modbus_simulator` | 本机 TCP 模拟器 |
| Modbus TCP simulator | `malformed_mbap_wrong_unit_no_resync_and_client_cap_stop_restart` | `janus-services / modbus_simulator` | 本机 TCP 模拟器 |
| Modbus RTU/TCP | `preview_no_wire_replacement_exact_confirm_only_once_and_ack` | `janus-services / modbus_write integration` | 本机 TCP |
| Modbus RTU/TCP | `rtu_virtual_write_echo_and_control_mutation_expiry` | `janus-services / modbus_write integration` | Windows 虚拟串口（单独启用） |
| Modbus RTU/TCP | `target_change_cancel_or_intervening_raw_or_read_cannot_submit_old_ticket` | `janus-services / modbus_write integration` | 本机 TCP |
| Modbus RTU/TCP | `wrong_write_echo_blocks_release_and_future_raw_without_retry` | `janus-services / modbus_write integration` | 本机 TCP |
| Modbus TCP simulator | `local_simulator_requires_explicit_start_stop_and_blocks_restart` | `janus-services / simulator API` | 本机 TCP 模拟器 |
| Modbus RTU/TCP | `expired_default_stream_admission_never_marks_or_queues_write` | `janus-transports / session` | L0 夹具 |
| Modbus RTU/TCP | `uncertain_write_and_rtu_echo_notices_do_not_claim_physical_success` | `janus-ui / protocols::modbus` | 界面夹具 |
| Modbus RTU/TCP | `write_draft_is_strict_unsigned_and_bounded` | `janus-ui / protocols::modbus` | 界面夹具 |
| Modbus RTU/TCP | `write_preview_exact_identity_draft_timeout_and_expiry_are_required` | `janus-ui / protocols::modbus` | 界面夹具 |
| Modbus TCP simulator | `simulator_draft_is_loopback_only_and_readonly_by_default` | `janus-ui / protocols::modbus simulator` | 界面夹具 |

### 代理 Modbus 授权、写入和独立模拟器（v0.6.8）

| 协议 | 测试用例 | 模块 | 验证方式 |
| --- | --- | --- | --- |
| Modbus RTU/TCP | `typed_modbus_write_requires_single_local_confirmation_and_owner` | `janus-services / lua_connect` | TCP 回环；实际对端与所有者 |
| Modbus RTU/TCP | `typed_owner_is_exclusive_and_guard_checked_under_admission` | `janus-transports / session` | L0 入队截止与租约 |
| Modbus RTU/TCP | `owned_simulator_exact_generation_and_no_adoption` | `janus-services / modbus_simulator` | 本地内存，不跨所有者接管 |
| Modbus RTU/TCP | `owned_simulator_real_loopback_local_gate_and_revoked_worker_without_pump` | `janus-services / modbus_simulator` | 本机 TCP，无 UI tick |
| Modbus RTU/TCP | `owned_simulator_drop_cancel_and_expired_do_not_leave_listener` | `janus-services / modbus_simulator` | 本机 TCP 租约生命周期 |
| Modbus RTU/TCP | `same_endpoint_restart_rejects_stale_local_actions` | `janus-services / modbus_simulator` | 同端口代际 |
| Modbus RTU/TCP | `schema_one_retains_prior_bits_but_cannot_grant_write_or_simulator` | `janus-ui / MCP store` | 旧配置迁移 |
| Modbus RTU/TCP | `write_schema_requires_exact_scope_and_function_specific_values` | `janus-ui / MCP typed` | 工具契约及参数 |
| Modbus RTU/TCP | `http_two_owners_typed_modbus_udp_and_exact_revocation` | `janus-ui / MCP typed_fixture` | 真实 HTTP 回环，FC5/6/15/16 |
| Modbus RTU/TCP | `http_two_owners_typed_modbus_udp_and_exact_wall_expiry_without_render` | `janus-ui / MCP typed_fixture` | 真实 HTTP 与受控信任时钟 |
| Modbus RTU/TCP | `modbus_write_and_simulator_require_independent_run_grants` | `janus-automation-lua / worker` | 真实 Worker，软件 Host |
| Modbus RTU/TCP | `typed_worker_hostlink_udp_and_modbus_roundtrip` | `janus-ui / Lua typed_ui` | 显式启用真实 Worker、HostLink、本机 TCP/UDP |
| Modbus RTU/TCP | `remote_modbus_review_click_only_submits_after_explicit_confirm` | `janus-ui / remote_modbus_write` | 离屏真实 GPUI 按键与本机 TCP |
