pub mod descriptor;
pub mod protocol;
#[cfg(target_os = "linux")]
pub mod usbdevfs;

pub use descriptor::LampArrayReportIds;
pub use protocol::{LampArrayAttributes, build_control_report, build_multi_update_reports};
#[cfg(target_os = "linux")]
pub use usbdevfs::{
    KNOWN_TARGETS, LampArrayTarget, UsbLampArrayDevice, discover, discover_excluding,
};
