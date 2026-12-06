pub mod descriptor;
pub mod protocol;
pub mod usbdevfs;

pub use descriptor::LampArrayReportIds;
pub use protocol::{LampArrayAttributes, build_control_report, build_multi_update_reports};
pub use usbdevfs::{KNOWN_TARGETS, LampArrayTarget, UsbLampArrayDevice, discover};
