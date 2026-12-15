//! Goodix production DFU driver ported from combridge-rust 1e49bcb.
//! BLE lifecycle belongs to Janus; bootloader and flash rules belong to the driver.
pub mod driver;
pub mod engine;
pub mod error;
pub mod firmware;
pub mod frame;
pub mod link;

pub mod transport;
pub mod util;

#[cfg(test)]
pub mod mock;
#[cfg(test)]
mod tests;

use super::{LiveProgress, OtaChannel, OtaLink, UpgradeOptions};
use engine::plan::{Route, TargetAddress, TransferMode, TransferOptions};
use engine::{DfuEngine, DfuPlan, EngineConfig, ProgressEvent, ProgressSink, Stage};
use error::DfuError;
use firmware::{ChipInfo, DfuImage, ensure_status};
use frame::basic::opcode;
use link::BasicLink;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use transport::{
    Channel, NotificationStream, ReconnectHint, Service, Transport, TransportCapabilities,
    WriteMode,
};
pub const PARTITION_ALIGN: u32 = 0x1000;

/// 双区写入地址：加载地址之后、按 4 KiB 对齐的镜像分区起始地址。
///
/// 分区大小取 `max(4 KiB, ceil(image_len / 4 KiB) * 4 KiB)`，结果再做 4 KiB 对齐，
/// 保证双区升级的写入地址满足最小 Flash 分区约束。地址溢出时返回 `None`。
pub fn dual_bank_address(load_addr: u32, image_len: u32) -> Option<u32> {
    let partition = ceil_to_align(image_len.max(1))?;
    ceil_to_align(load_addr.checked_add(partition)?)
}

fn ceil_to_align(value: u32) -> Option<u32> {
    Some(value.checked_add(PARTITION_ALIGN - 1)? & !(PARTITION_ALIGN - 1))
}
/// Flash 模式：单区原地升级或双区后台拷贝。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BankMode {
    /// 写入镜像加载地址（单区）。
    Single,
    /// 写入加载地址之后的另一个分区（双区）。
    Dual,
}

fn build_transfer_options(
    options: &UpgradeOptions,
    image: &DfuImage,
) -> Result<TransferOptions, String> {
    let route = match options
        .route
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        None | Some("auto") => Route::Auto,
        Some("normal") => Route::Normal,
        Some("fastService") | Some("fast_service") | Some("fast") => Route::FastService,
        Some(other) => {
            return Err(format!(
                "未知的 Goodix 路由: {other}（可选 auto / normal / fastService）"
            ));
        }
    };

    let mode = match options
        .transfer_mode
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        None | Some("auto") => TransferMode::Auto,
        Some("normal") => TransferMode::Normal,
        Some("fast") => TransferMode::Fast,
        Some(other) => {
            return Err(format!(
                "未知的 Goodix 传输模式: {other}（可选 auto / normal / fast）"
            ));
        }
    };

    let bank = match options
        .bank_mode
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        None | Some("dual") => BankMode::Dual,
        Some("single") => BankMode::Single,
        Some(other) => {
            return Err(format!(
                "未知的 Goodix Flash 模式: {other}（可选 dual / single）"
            ));
        }
    };

    let explicit = options
        .target_address
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let target = match bank {
        BankMode::Single => TargetAddress::LoadAddress,
        BankMode::Dual => match explicit {
            Some(value) => {
                let address = util::parse_hex_u32(value)
                    .ok_or_else(|| format!("无效的 Goodix 写入地址: {value}（需为十六进制）"))?;
                validate_dual_address(image, address)?;
                TargetAddress::Explicit(address)
            }
            None => TargetAddress::Explicit(computed_dual_address(image)?),
        },
    };

    Ok(TransferOptions {
        route,
        mode,
        target,
        run_immediately: options.run_immediately.unwrap_or(true),
        control_command: None,
    })
}

/// 按镜像加载地址与 4 KiB 对齐的镜像大小计算双区写入地址。
fn computed_dual_address(image: &DfuImage) -> Result<u32, String> {
    dual_bank_address(image.boot_info().load_addr, image.len() as u32)
        .ok_or_else(|| String::from("无法计算双区写入地址（加载地址溢出）"))
}

/// 校验用户指定的双区写入地址：4 KiB 对齐、与加载地址不同，且分区不小于 4 KiB。
fn validate_dual_address(image: &DfuImage, address: u32) -> Result<(), String> {
    let load = image.boot_info().load_addr;
    if address == load {
        return Err(format!("双区写入地址不能与镜像加载地址相同: 0x{load:08X}"));
    }
    if !address.is_multiple_of(PARTITION_ALIGN) {
        return Err(format!("Goodix 双区写入地址必须 4K 对齐: 0x{address:08X}"));
    }
    if address.abs_diff(load) < PARTITION_ALIGN {
        return Err(format!(
            "Goodix 双区写入地址与加载地址 0x{load:08X} 的分区小于 4K"
        ));
    }
    Ok(())
}

pub(super) fn metadata(bytes: &[u8], info: &mut super::PackageInfo) -> Result<(), super::OtaError> {
    let parsed = DfuImage::parse(bytes.to_vec()).map_err(|_| super::OtaError::InvalidImage)?;
    let boot = parsed.boot_info();
    info.load_address = Some(format!("0x{:08X}", boot.load_addr));
    info.dual_bank_address =
        dual_bank_address(boot.load_addr, parsed.len() as u32).map(|addr| format!("0x{addr:08X}"));
    let key_value = |k: &str, v: String| (k.to_owned(), v);

    let mut fields = vec![
        key_value("loadAddr", format!("0x{:08X}", boot.load_addr)),
        key_value("runAddr", format!("0x{:08X}", boot.run_addr)),
        key_value("checksum", format!("0x{:08X}", boot.checksum)),
        key_value("binSize", boot.bin_size.to_string()),
        key_value("version", parsed.img_info.version.to_string()),
        key_value("signed", parsed.signed.to_string()),
        key_value("encrypted", parsed.encrypted.to_string()),
    ];
    let comments = parsed.img_info.comments_str();
    if !comments.is_empty() {
        fields.push(key_value("comments", comments));
    }

    fields.retain(|(_, v)| super::safe_text(v));
    info.details = fields;
    Ok(())
}
impl From<Channel> for OtaChannel {
    fn from(c: Channel) -> Self {
        match c {
            Channel::DfuNotify => Self::DfuNotify,
            Channel::DfuWrite => Self::DfuWrite,
            Channel::DfuControl => Self::DfuControl,
            Channel::FastCommand => Self::FastCommand,
            Channel::FastData => Self::FastData,
        }
    }
}
struct Adapter(Arc<dyn OtaLink>, Arc<AtomicBool>);
#[async_trait::async_trait]
impl Transport for Adapter {
    async fn connect(&self) -> error::Result<()> {
        Ok(())
    }
    async fn disconnect(&self) -> error::Result<()> {
        Ok(())
    }
    fn capabilities(&self) -> TransportCapabilities {
        let mut services = vec![];
        if self.0.supports(OtaChannel::DfuNotify) && self.0.supports(OtaChannel::DfuWrite) {
            services.push(Service::Dfu);
        }
        if self.0.supports(OtaChannel::FastCommand) && self.0.supports(OtaChannel::FastData) {
            services.push(Service::FastDfu);
        }
        let indicate_channels = [
            Channel::DfuControl,
            Channel::DfuNotify,
            Channel::FastCommand,
        ]
        .into_iter()
        .filter(|c| self.0.indicates((*c).into()))
        .collect();
        TransportCapabilities {
            services,
            indicate_channels,
            mtu: self.0.mtu(),
        }
    }
    async fn subscribe(&self, c: Channel) -> error::Result<NotificationStream> {
        self.0.subscribe(c.into()).map_err(DfuError::Transport)
    }
    async fn write(&self, c: Channel, bytes: &[u8], mode: WriteMode) -> error::Result<()> {
        let response = match mode {
            WriteMode::Auto => None,
            WriteMode::WithResponse => Some(true),
            WriteMode::WithoutResponse => Some(false),
        };
        for chunk in bytes.chunks(usize::from(self.0.mtu().max(23) - 3)) {
            if self.1.load(Ordering::Acquire) {
                return Err(DfuError::Cancelled);
            }
            self.0
                .write(c.into(), chunk, response)
                .map_err(DfuError::Transport)?;
        }
        Ok(())
    }
    async fn reconnect(&self, h: ReconnectHint) -> error::Result<()> {
        tokio::time::sleep(h.delay).await;
        if self.1.load(Ordering::Acquire) {
            return Err(DfuError::Cancelled);
        }
        self.0.reconnect(h.address).map_err(DfuError::Transport)
    }
    fn address(&self) -> Option<String> {
        Some(self.0.address())
    }
    fn mark_expected_disconnect(&self) {
        self.0.mark_expected_disconnect();
    }
}
pub(super) async fn preflight(
    link: Arc<dyn OtaLink>,
    cancel: Arc<AtomicBool>,
) -> error::Result<String> {
    let adapter = Adapter(link, cancel);
    let caps = adapter.capabilities();
    if !caps.has_service(Service::Dfu) {
        return if caps.has_service(Service::FastDfu) {
            Ok(format!("Fast DFU · MTU {}", caps.mtu))
        } else {
            Err(DfuError::Unsupported("Goodix DFU".into()))
        };
    }
    let mut basic = BasicLink::new(
        Arc::new(adapter),
        EngineConfig::default().command_timeout,
        true,
    )
    .await?;
    let payload = basic.request(opcode::GET_INFO, &[]).await?;
    let (&status, data) = payload
        .split_first()
        .ok_or_else(|| DfuError::Protocol("GET_INFO".into()))?;
    ensure_status(status)?;
    let chip = ChipInfo::from_bytes(data)?;
    let version = if caps.indicates(Channel::DfuControl) {
        2
    } else {
        chip.dfu_version.max(1)
    };
    let fast = if caps.has_service(Service::FastDfu) {
        " + Fast DFU"
    } else {
        ""
    };
    Ok(format!(
        "DFU V{version}{fast} · SDK {}.{}.{} · Stack {}.{}.{} · SVN 0x{:08X} · SCA 0x{:08X} · MTU {}",
        chip.sdk_major,
        chip.sdk_minor,
        chip.sdk_build,
        chip.stack_major,
        chip.stack_minor,
        chip.stack_build,
        chip.stack_svn,
        chip.sca_address(),
        caps.mtu
    ))
}
pub(super) async fn upgrade(
    link: Arc<dyn OtaLink>,
    bytes: &[u8],
    options: UpgradeOptions,
    cancel: Arc<AtomicBool>,
    progress: LiveProgress,
) -> error::Result<()> {
    let image = DfuImage::parse(bytes.to_vec())?;
    let opts = build_transfer_options(&options, &image).map_err(DfuError::Firmware)?;
    let adapter = Adapter(link, cancel.clone());
    let caps = adapter.capabilities();
    // START_COPY and WRITE_BOOT on the dedicated service always reset.
    // Auto selects the ordinary service first when both are present.
    if !opts.run_immediately
        && (opts.route == Route::FastService
            || (opts.route == Route::Auto
                && !caps.has_service(Service::Dfu)
                && caps.has_service(Service::FastDfu)))
    {
        return Err(DfuError::Unsupported(
            "Fast DFU requires immediate reset (START_COPY / WRITE_BOOT)".into(),
        ));
    }
    let engine = DfuEngine::new(Arc::new(adapter), EngineConfig::default());
    let (sink, mut events) = ProgressSink::channel();
    let consumer = async move {
        while let Some(event) = events.recv().await {
            match event {
                ProgressEvent::Stage(stage) => progress(
                    match stage {
                        Stage::Erase => "erasing",
                        Stage::Program => "transferring",
                        Stage::Verify => "verifying",
                        Stage::Reboot => "rebooting",
                        Stage::Complete => continue,
                        _ => "preparing",
                    }
                    .into(),
                    None,
                ),
                ProgressEvent::Transfer { written, total } => {
                    progress("transferring".into(), Some((written, total)))
                }
                ProgressEvent::Erase { erased, total } => {
                    progress("erasing".into(), Some((erased.into(), total.into())))
                }
                ProgressEvent::Completed(_) => progress("completed".into(), None),
                ProgressEvent::Message(msg) => tracing::info!(message=%msg),
            }
        }
    };
    let (result, ()) = tokio::join!(
        engine.execute(DfuPlan::firmware(image, opts), sink, cancel),
        consumer
    );
    result.map(|_| ())
}
