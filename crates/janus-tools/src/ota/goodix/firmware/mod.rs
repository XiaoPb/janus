//! 固件结构与校验。
//!
//! Portions derived from gr5xxx_dfu, MIT OR Apache-2.0.

pub mod boot_info;
pub mod chip_info;
pub mod image;
pub mod img_info;
pub mod overlap;
pub mod types;

pub use boot_info::{BOOT_INFO_LEN, BootInfo, regions_overlap};
pub use chip_info::{CHIP_INFO_LEN, ChipInfo};
pub use image::{DfuImage, sum_checksum};
pub use img_info::{COMMENTS_LEN, IMG_INFO_LEN, ImgInfo, VALID_PATTERN};
pub use overlap::{SCA_SIZE, check_overlap_v1, check_overlap_v2, ensure_no_overlap};
pub use types::{AppBootloaderExtraInfo, ImgInfoList, StartupBootInfo, ensure_status};
